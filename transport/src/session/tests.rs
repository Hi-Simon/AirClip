// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use std::cell::RefCell;

#[derive(Default)]
struct Desktop {
    offer: String,
    events: Vec<u32>,
    pasted: Vec<String>,
    reject: bool,
}
thread_local! {static DESKTOP:RefCell<Desktop> = RefCell::new(Desktop::default());}

extern "C" fn host(event: u32, data: *mut u8, len: u32) -> i32 {
    DESKTOP.with_borrow_mut(|pc| {
        pc.events.push(event);
        match event {
            TAKE if !pc.offer.is_empty() && pc.offer.len() <= len as usize => {
                unsafe {
                    std::ptr::copy_nonoverlapping(pc.offer.as_ptr(), data, pc.offer.len());
                }
                pc.offer.len() as i32
            }
            TAKE => 0,
            CONFIRM => i32::from(!pc.reject),
            RECEIVE => {
                let bytes = unsafe { std::slice::from_raw_parts(data, len as usize) };
                pc.pasted.push(String::from_utf8_lossy(bytes).to_string());
                1
            }
            _ => 1,
        }
    })
}

struct Fake {
    revision: i64,
    text: String,
    locked: bool,
    ignore_write: bool,
    race: bool,
    written: usize,
    reads: usize,
    bodies: usize,
}
impl Phone for Fake {
    async fn unlocked(&mut self) -> Result<bool> {
        Ok(!self.locked)
    }
    async fn read(&mut self, limit: Option<usize>) -> Result<Snapshot> {
        self.reads += 1;
        self.bodies += usize::from(limit.is_some());
        if self.race && self.reads == 3 {
            self.revision += 1
        }
        Ok(Snapshot {
            revision: self.revision,
            candidate: !self.text.is_empty(),
            text: limit.map(|_| Zeroizing::new(self.text.clone())),
        })
    }
    async fn write(&mut self, text: &str) -> Result<()> {
        self.written += 1;
        if !self.ignore_write {
            self.text = text.into();
            self.revision += 1;
        }
        Ok(())
    }
    async fn changed(&mut self) {
        std::future::pending().await
    }
}
fn setup() -> (Sync, Fake) {
    DESKTOP.set(Desktop {
        offer: "PC 🔧\r\n ".into(),
        ..Default::default()
    });
    let sync = Sync::new(
        Config {
            factor: 1,
            send: true,
            receive: true,
            limit: 65536,
        },
        host,
    );
    let phone = Fake {
        revision: 10,
        text: "旧内容".into(),
        locked: false,
        ignore_write: false,
        race: false,
        written: 0,
        reads: 0,
        bodies: 0,
    };
    (sync, phone)
}

#[tokio::test]
async fn initial_receive_and_monitor_do_not_reserve_send_buffer() {
    let (mut s, mut p) = setup();
    s.step(&mut p, false).await.unwrap();
    p.revision += 1;
    s.step(&mut p, false).await.unwrap();
    assert_eq!(s.scratch.capacity(), 0);
    s.step(&mut p, true).await.unwrap();
    assert!(s.scratch.iter().all(|c| *c == 0));
}

#[tokio::test(start_paused = true)]
async fn modes_slow_fallback_and_never_delay_explicit_wakes() {
    let mut counts = Vec::new();
    for factor in [1, 2, 4] {
        let (mut sync, mut phone) = setup();
        sync.config.factor = factor;
        let state = Signals::default();
        {
            let session = run(&mut phone, &state, sync.config, host);
            tokio::pin!(session);
            assert!(
                timeout(Duration::from_secs(15), session.as_mut())
                    .await
                    .is_err()
            );
            state.request(SEND);
            assert!(
                timeout(Duration::from_millis(3), session.as_mut())
                    .await
                    .is_err()
            );
        }
        assert_eq!(phone.written, 1);
        counts.push(phone.reads);
    }
    assert!(counts[0] > counts[1] && counts[1] > counts[2]);
}

#[tokio::test(start_paused = true)]
async fn merged_wakes_do_not_create_a_read_backlog() {
    let (s, mut phone) = setup();
    let signals = Signals::default();
    for _ in 0..10000 {
        signals.request(REFRESH);
    }
    assert!(
        timeout(
            Duration::from_millis(100),
            run(&mut phone, &signals, s.config, host)
        )
        .await
        .is_err()
    );
    assert_eq!((phone.reads, phone.bodies, phone.written), (1, 0, 0));
}

#[tokio::test(start_paused = true)]
async fn idle_day_reads_only_metadata_and_stays_bounded() {
    let (s, mut p) = setup();
    let signals = Signals::default();
    assert!(
        timeout(
            Duration::from_secs(86400),
            run(&mut p, &signals, s.config, host)
        )
        .await
        .is_err()
    );
    assert!(p.reads > 17000 && p.reads < 17400);
    assert_eq!((p.bodies, p.written), (0, 0));
    println!("模拟 24 小时空闲的元数据检查次数 {}", p.reads);
}

#[tokio::test(start_paused = true)]
async fn locked_day_never_reads_metadata_or_text() {
    let (s, mut p) = setup();
    p.locked = true;
    let signals = Signals::default();
    assert!(
        timeout(
            Duration::from_secs(86400),
            run(&mut p, &signals, s.config, host)
        )
        .await
        .is_err()
    );
    assert_eq!((p.reads, p.bodies, p.written), (0, 0, 0));
    let n = DESKTOP.with_borrow(|pc| pc.events.len());
    assert!(n > 17000 && n <= 17281);
}

#[tokio::test]
async fn send_only_checks_generation_without_pulling_phone_text() {
    let (mut s, mut p) = setup();
    s.config.receive = false;
    s.step(&mut p, false).await.unwrap();
    s.step(&mut p, true).await.unwrap();
    assert_eq!(p.written, 1);
    p.text = "仅在设备上".into();
    p.revision += 1;
    s.step(&mut p, false).await.unwrap();
    assert_eq!(p.bodies, 0);
    DESKTOP.with_borrow(|pc| assert!(pc.pasted.is_empty() && pc.events.contains(&WRITTEN)));
}

#[tokio::test]
async fn skip_without_pulling_body() {
    let (mut s, mut p) = setup();
    s.step(&mut p, false).await.unwrap();
    p.text.clear();
    p.revision += 1;
    s.step(&mut p, false).await.unwrap();
    assert_eq!(p.reads, 2);
    DESKTOP.with_borrow(|pc| assert!(pc.pasted.is_empty()));
}

#[tokio::test]
async fn no_history_and_no_echo() {
    let (mut s, mut p) = setup();
    s.step(&mut p, true).await.unwrap();
    assert_eq!(p.written, 0);
    s.step(&mut p, true).await.unwrap();
    assert_eq!(p.text, "PC 🔧\r\n ");
    assert!(s.scratch.iter().all(|b| *b == 0));
    s.step(&mut p, false).await.unwrap();
    p.text = " iPhone\n ".into();
    p.revision += 1;
    for _ in 0..3 {
        s.step(&mut p, false).await.unwrap();
    }
    DESKTOP.with_borrow(|pc| assert_eq!(pc.pasted, [" iPhone\n "]));
    assert_eq!(p.written, 1);
}

#[tokio::test]
async fn lock_restarts_both_baselines() {
    let (mut s, mut p) = setup();
    s.step(&mut p, false).await.unwrap();
    p.locked = true;
    p.revision += 1;
    s.step(&mut p, true).await.unwrap();
    assert_eq!(p.reads, 1);
    p.locked = false;
    s.step(&mut p, true).await.unwrap();
    assert_eq!(p.written, 0);
    DESKTOP.with_borrow(|pc| {
        assert!(pc.pasted.is_empty());
        assert!(pc.events.contains(&LOCK))
    });
}

#[tokio::test]
async fn twenty_lock_cycles_suppress_offline_copies_and_resume_each_direction() {
    let (mut s, mut p) = setup();
    s.step(&mut p, false).await.unwrap();
    for cycle in 0..20 {
        let before = (p.reads, p.bodies, p.written);
        p.locked = true;
        p.revision += 1;
        p.text = "锁屏时不得补发".to_owned();
        s.step(&mut p, true).await.unwrap();
        s.step(&mut p, false).await.unwrap();
        assert_eq!((p.reads, p.bodies, p.written), before);
        p.locked = false;
        s.step(&mut p, true).await.unwrap();
        assert_eq!((p.bodies, p.written), (before.1, before.2));
        DESKTOP.with_borrow(|pc| assert_eq!(pc.pasted.len(), cycle));
        p.revision += 1;
        p.text = format!("解锁后的手机 {cycle}");
        s.step(&mut p, false).await.unwrap();
        DESKTOP.with_borrow_mut(|pc| {
            assert_eq!(pc.pasted.last(), Some(&p.text));
            pc.offer = format!("解锁后的电脑 {cycle}");
        });
        s.step(&mut p, true).await.unwrap();
        assert_eq!(p.text, format!("解锁后的电脑 {cycle}"));
        assert_eq!(p.written, cycle + 1);
    }
    DESKTOP.with_borrow(|pc| assert_eq!(pc.pasted.len(), 20));
}

#[tokio::test]
async fn refuses_stale_phone_or_stale_local() {
    let (mut s, mut p) = setup();
    p.race = true;
    s.step(&mut p, false).await.unwrap();
    s.step(&mut p, true).await.unwrap();
    assert_eq!(p.written, 0);
    DESKTOP.with_borrow_mut(|pc| pc.reject = true);
    s.step(&mut p, true).await.unwrap();
    assert_eq!(p.written, 0);
    assert!(s.scratch.iter().all(|b| *b == 0));
}

#[tokio::test]
async fn unconfirmed_writes_do_not_succeed() {
    let (mut s, mut p) = setup();
    s.step(&mut p, false).await.unwrap();
    p.ignore_write = true;
    assert_eq!(s.step(&mut p, true).await, Err(Fault::Incompatible));
    DESKTOP.with_borrow(|pc| assert!(!pc.events.contains(&WRITTEN)));
    assert!(s.scratch.iter().all(|b| *b == 0));
}

#[tokio::test]
async fn restricts_direction_and_concurrent_changes() {
    let (mut s, mut p) = setup();
    s.step(&mut p, false).await.unwrap();
    p.revision += 1;
    s.step(&mut p, true).await.unwrap();
    s.config.receive = false;
    p.revision += 1;
    s.step(&mut p, false).await.unwrap();
    s.config.send = false;
    s.step(&mut p, true).await.unwrap();
    assert_eq!(p.written, 0);
    DESKTOP.with_borrow(|pc| assert!(pc.pasted.is_empty()));
}

#[tokio::test]
async fn two_hundred_synthetic_copies() {
    let (mut s, mut p) = setup();
    s.step(&mut p, false).await.unwrap();
    for i in 0..100 {
        let sent = format!("  W{i:03} 🐾\r\n");
        DESKTOP.with_borrow_mut(|pc| pc.offer = sent.clone());
        s.step(&mut p, true).await.unwrap();
        assert_eq!(p.text, sent);
        p.revision += 1;
        p.text = format!(" 手机{i:03} \n");
        s.step(&mut p, false).await.unwrap();
        DESKTOP.with_borrow(|pc| assert_eq!(pc.pasted.last(), Some(&p.text)));
    }
    DESKTOP.with_borrow(|pc| assert_eq!(pc.pasted.len(), 100));
    assert_eq!(p.written, 100);
}

thread_local! {
    static LAST_FRAME:std::sync::Arc<Signals>=Default::default();
    static CLOSING:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
}
// 模拟 Windows 完成反向写入时关闭会话，同一时刻仍排队着一次真实设备的变更通知。
extern "C" fn close_on_written(event: u32, data: *mut u8, len: u32) -> i32 {
    if CLOSING.get() {
        return 0;
    }
    let result = host(event, data, len);
    if event == READY {
        LAST_FRAME.with(|state| state.request(SEND));
    }
    if event == WRITTEN {
        CLOSING.set(true);
        LAST_FRAME.with(|state| state.request(STOP | REFRESH));
    }
    result
}
#[tokio::test]
async fn cancel_after_confirmed_write_wins_over_queued_refresh() {
    let (control, mut phone) = setup();
    CLOSING.set(false);
    let state = LAST_FRAME.with(Clone::clone);
    let outcome = tokio::select! {
        biased;
        _=state.cancelled()=>Ok(()),
        r=run(&mut phone,&state,control.config,close_on_written)=>r,
        _=tokio::time::sleep(Duration::from_secs(1))=>Err(Fault::Expired),
    };
    assert_eq!(phone.written, 1);
    assert_eq!(outcome, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn stop_is_latched_before_start_and_never_reopens() {
    let (sync, mut phone) = setup();
    let state = Signals::default();
    state.request(SEND);
    state.request(STOP);
    state.request(REFRESH | SEND);
    for _ in 0..2 {
        timeout(Duration::from_millis(1), state.cancelled())
            .await
            .unwrap();
        assert_eq!(
            timeout(
                Duration::from_millis(1),
                run(&mut phone, &state, sync.config, host)
            )
            .await
            .unwrap(),
            Ok(())
        );
    }
    assert_eq!((phone.reads, phone.bodies, phone.written), (0, 0, 0));
    DESKTOP.with_borrow(|pc| assert!(pc.events.is_empty()));
}

#[tokio::test]
async fn a_real_refusal_is_not_a_successful_stop() {
    extern "C" fn deny(_: u32, _: *mut u8, _: u32) -> i32 {
        0
    }
    let (sync, mut phone) = setup();
    assert_eq!(
        run(&mut phone, &Signals::default(), sync.config, deny).await,
        Err(Fault::Denied)
    );
    assert_eq!((phone.reads, phone.written), (0, 0));
}
