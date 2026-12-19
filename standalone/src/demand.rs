// SPDX-License-Identifier: GPL-2.0-only
//! 仅保存一项手机侧描述，直到 Windows 消费者索取位图。没有后台轮询或正文缓存。
//! 一个窗口对应一个活动会话。每次替换即失效，旧任务无法向新一代应答。
use crate::{media::Offer, pixels::Bytes};
use std::{
    sync::{
        Mutex,
        mpsc::{Receiver, SyncSender, sync_channel},
    },
    time::{Duration, Instant},
};

// WM_RENDERFORMAT 的调用方可能有自己的超时，收到取消信号会立即中断。
#[cfg(not(test))]
pub(crate) const WAIT: Duration = Duration::from_secs(25);
#[cfg(test)]
pub(crate) const WAIT: Duration = Duration::from_millis(2200);
const UNCONFIRMED: Duration = Duration::from_secs(120);
pub static PENDING: Slot = Slot::new();
use crate::rich::{Choice, TARGETS, Target};
pub static TEXTS: [Slot<Choice>; 3] = [const { Slot::new() }; 3];
pub fn text(target: Target) -> &'static Slot<Choice> {
    &TEXTS[match target {
        Target::Plain => 0,
        Target::Html => 1,
        Target::Rtf => 2,
    }]
}
pub fn invalidate_text(offer: Option<crate::rich::Offer>) {
    for target in TARGETS {
        text(target).invalidate(offer.and_then(|t| t.choice(target)))
    }
}
pub fn cancel(owner: usize) {
    PENDING.cancel(owner);
    for slot in &TEXTS {
        slot.cancel(owner)
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    owner: usize,
    id: u64,
}
struct Entry<T> {
    key: Key,
    offer: T,
    confirmed: Instant,
    attempts: u8,
    job: Option<Job<T>>,
    waiting: bool,
    skip_preview: bool,
}
struct State<T> {
    next: u64,
    entry: Option<Entry<T>>,
}
pub struct Slot<T = Offer>(Mutex<State<T>>);
pub struct Job<T = Offer> {
    key: Key,
    pub offer: T,
    deadline: Instant,
    tx: SyncSender<Bytes>,
}
pub struct Request<'a, T: Copy + PartialEq = Offer> {
    slot: &'a Slot<T>,
    key: Key,
    deadline: Instant,
    receiver: Receiver<Bytes>,
    pub offer: T,
}
impl<T> Entry<T> {
    fn live(&self) -> bool {
        self.confirmed.elapsed() < UNCONFIRMED
    }
}
impl<T: Copy + PartialEq> Slot<T> {
    pub(crate) const fn new() -> Self {
        Self(Mutex::new(State {
            next: 0,
            entry: None,
        }))
    }
    pub fn arm(&self, owner: usize, offer: T) {
        let mut s = self.0.lock().unwrap();
        s.next = s.next.wrapping_add(1);
        s.entry = Some(Entry {
            key: Key { owner, id: s.next },
            offer,
            confirmed: Instant::now(),
            attempts: 0,
            job: None,
            waiting: false,
            skip_preview: false,
        });
    }
    pub fn cancel(&self, owner: usize) {
        let mut s = self.0.lock().unwrap();
        if s.entry.as_ref().is_some_and(|p| p.key.owner == owner) {
            s.entry = None
        }
    }
    pub fn invalidate(&self, current: Option<T>) {
        let mut s = self.0.lock().unwrap();
        if let Some(p) = s.entry.as_mut() {
            // 已解锁会话持续确认的同一代可一直粘贴。停用、锁屏和新的复制仍立即撤销。
            if Some(p.offer) == current && p.live() {
                p.confirmed = Instant::now();
            } else {
                s.entry = None;
            }
        }
    }
    pub fn request(&self, owner: usize) -> Option<Request<'_, T>> {
        self.request_format(owner, false)
    }
    pub fn request_format(&self, owner: usize, preview: bool) -> Option<Request<'_, T>> {
        let mut s = self.0.lock().unwrap();
        let e = s.entry.as_mut()?;
        if e.key.owner != owner
            || (preview && e.skip_preview)
            || e.waiting
            || !e.live()
            || e.attempts >= 2
        {
            return None;
        }
        // 同一剪贴板代次允许一次失败重试，但上一份迟到的回复绝不可用。
        e.waiting = true;
        e.attempts += 1;
        let (tx, receiver) = sync_channel(1);
        let deadline = Instant::now() + WAIT;
        let key = e.key;
        e.job = Some(Job {
            key,
            offer: e.offer,
            deadline,
            tx,
        });
        Some(Request {
            slot: self,
            key,
            deadline,
            receiver,
            offer: e.offer,
        })
    }
    pub fn claim(&self) -> Option<Job<T>> {
        self.0.lock().unwrap().entry.as_mut()?.job.take()
    }
    fn valid(&self, key: Key, deadline: Instant) -> bool {
        Instant::now() < deadline
            && self
                .0
                .lock()
                .unwrap()
                .entry
                .as_ref()
                .is_some_and(|e| e.key == key && e.live() && e.waiting)
    }
    fn finish(&self, key: Key, success: bool) {
        let mut s = self.0.lock().unwrap();
        let id = s.next.wrapping_add(1);
        let Some(e) = s.entry.as_mut() else { return };
        if e.key != key {
            return;
        }
        if success || !e.live() || e.attempts >= 2 {
            s.entry = None;
            return;
        }
        e.waiting = false;
        e.job = None;
        e.key.id = id;
        s.next = id;
    }
    #[cfg(test)]
    pub fn armed(&self, owner: usize) -> bool {
        self.0
            .lock()
            .unwrap()
            .entry
            .as_ref()
            .is_some_and(|e| e.key.owner == owner && e.live() && !e.waiting)
    }
}
impl<T: Copy + PartialEq> Job<T> {
    pub fn live(&self, slot: &Slot<T>) -> bool {
        slot.valid(self.key, self.deadline)
    }
    pub fn answer(self, slot: &Slot<T>, body: Bytes) -> bool {
        self.live(slot) && self.tx.try_send(body).is_ok()
    }
}
impl<T: Copy + PartialEq> Request<'_, T> {
    pub fn live(&self) -> bool {
        self.slot.valid(self.key, self.deadline)
    }
    #[cfg(test)]
    pub fn ready(&self) -> Option<Bytes> {
        self.receiver.try_recv().ok().filter(|_| self.live())
    }
    pub fn wait(&self, allowed: impl Fn() -> bool) -> Option<Bytes> {
        // 只在同步处理 WM_RENDERFORMAT 时等待，锁屏或停用后尽快返回。
        while self.live() && allowed() {
            let t = self
                .deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(40));
            match self.receiver.recv_timeout(t) {
                Ok(data) => return (self.live() && allowed()).then_some(data),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => break,
            }
        }
        None
    }
    pub fn unsupported_preview(self) {
        // 本机缺少解码器时不再为同一版本重复尝试位图，但原始格式必须保留。
        {
            let mut state = self.slot.0.lock().unwrap();
            if let Some(e) = state.entry.as_mut().filter(|e| e.key == self.key) {
                e.skip_preview = true;
            }
        }
        self.next_format()
    }
    pub fn next_format(self) {
        // 已成功交给系统的格式永久由 Windows 保存到下一次复制。
        // 重置的是另一格式的失败次数，旧任务的迟到回复仍因 key 改变而无效。
        let mut state = self.slot.0.lock().unwrap();
        if let Some(e) = state.entry.as_mut().filter(|e| e.key == self.key) {
            e.attempts = 0;
        }
        drop(state);
    }
    pub fn complete(self) {
        self.slot.finish(self.key, true)
    }
}
impl<T: Copy + PartialEq> Drop for Request<'_, T> {
    fn drop(&mut self) {
        self.slot.finish(self.key, false)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn offer(revision: i64) -> Offer {
        Offer {
            revision,
            format: crate::media::Format::Png,
            size: Some(1024),
        }
    }
    fn blob() -> Bytes {
        Bytes::new(vec![1, 2, 3])
    }
    #[test]
    fn unused_no_fetch_coalesce_and_replace() {
        let slot = Slot::new();
        slot.arm(1, offer(3));
        assert!(slot.claim().is_none() && slot.request(2).is_none());
        let req = slot.request(1).unwrap();
        let old = slot.claim().unwrap();
        assert!(slot.request(1).is_none() && slot.claim().is_none());
        slot.arm(1, offer(4));
        assert!(!old.answer(&slot, blob()));
        assert!(req.ready().is_none());
        drop(req);
        let next = slot.request(1).unwrap();
        let new = slot.claim().unwrap();
        assert_eq!(new.offer.revision, 4);
        assert!(new.answer(&slot, blob()));
        assert_eq!(next.wait(|| true).unwrap(), blob());
        next.complete();
        assert!(slot.request(1).is_none())
    }
    #[test]
    fn deadline_drops_hung_producer_and_accepts_only_retry() {
        let slot = Slot::new();
        slot.arm(11, offer(2));
        let start = Instant::now();
        let first = slot.request(11).unwrap();
        let producer = slot.claim().unwrap();
        assert!(first.wait(|| true).is_none());
        let elapsed = start.elapsed();
        assert!(elapsed >= WAIT && elapsed < WAIT + Duration::from_secs(2));
        assert!(!first.live() && !producer.live(&slot));
        drop(first);
        let second = slot.request(11).unwrap();
        assert!(!producer.answer(&slot, blob()));
        let next = slot.claim().unwrap();
        assert!(next.answer(&slot, blob()));
        assert_eq!(second.wait(|| true).unwrap(), blob());
        second.complete();
        assert!(slot.request(11).is_none());
        std::println!(
            "无响应提供方等待 {} ms 后返回，迟到回复被丢弃",
            elapsed.as_millis()
        );
    }
    #[test]
    fn lock_after_bytes_and_before_commit_discards_result() {
        let slot = Slot::new();
        slot.arm(1, offer(9));
        let request = slot.request(1).unwrap();
        let job = slot.claim().unwrap();
        assert!(job.answer(&slot, blob()));
        let got = request.wait(|| true).unwrap();
        slot.cancel(1);
        assert_eq!(got, blob());
        assert!(!request.live());
    }
    #[test]
    fn one_small_slot_for_all_unconsumed_copies() {
        let slot = Slot::new();
        let bytes = std::mem::size_of_val(&slot);
        assert!(bytes <= 512);
        for i in 0..100_000 {
            slot.arm(8, offer(i));
            assert!(slot.claim().is_none());
        }
        let request = slot.request(8).unwrap();
        let job = slot.claim().unwrap();
        assert_eq!(job.offer.revision, 99_999);
        assert!(job.answer(&slot, blob()));
        assert!(request.wait(|| true).is_some());
        request.complete();
        std::println!("100000 次替换复用一个 {} 字节结构，最后一代只取一次", bytes);
    }
    #[test]
    fn one_image_can_supply_multiple_native_formats_and_a_preview() {
        let slot = Slot::new();
        slot.arm(9, offer(1));
        for _ in 0..6 {
            let req = slot.request(9).unwrap();
            let job = slot.claim().unwrap();
            assert!(job.answer(&slot, blob()));
            assert!(req.ready().is_some());
            req.next_format();
        }
        slot.cancel(9);
        assert!(!slot.armed(9));
    }
    #[test]
    fn preview_failure_does_not_discard_native_format() {
        let slot = Slot::new();
        slot.arm(7, offer(1));
        let req = slot.request_format(7, true).unwrap();
        req.unsupported_preview();
        assert!(slot.request_format(7, true).is_none());
        let req = slot.request(7).unwrap();
        assert!(slot.claim().unwrap().answer(&slot, blob()));
        assert!(req.ready().is_some());
        req.next_format();
        assert!(slot.request_format(7, true).is_none());
        slot.arm(7, offer(2));
        assert!(slot.request_format(7, true).is_some());
    }
    #[test]
    fn confirmed_offer_stays_available_without_holding_content() {
        let slot = Slot::new();
        slot.arm(5, offer(88));
        for _ in 0..5 {
            slot.0.lock().unwrap().entry.as_mut().unwrap().confirmed =
                Instant::now() - Duration::from_secs(90);
            slot.invalidate(Some(offer(88)));
        }
        assert!(slot.armed(5));
        let request = slot.request(5).unwrap();
        slot.invalidate(Some(offer(89)));
        assert!(!request.live());
    }
    #[test]
    fn stale_timeout_cancel_and_bounded_retries() {
        let slot = Slot::new();
        slot.arm(1, offer(3));
        let first = slot.request(1).unwrap();
        let late = slot.claim().unwrap();
        drop(first);
        let second = slot.request(1).unwrap();
        assert!(!late.answer(&slot, blob()));
        assert!(second.wait(|| false).is_none());
        drop(second);
        assert!(slot.request(1).is_none());
        slot.arm(1, offer(6));
        let req = slot.request(1).unwrap();
        slot.invalidate(Some(offer(7)));
        assert!(!req.live() && slot.claim().is_none());
        slot.arm(1, offer(7));
        let req = slot.request(1).unwrap();
        slot.cancel(1);
        assert!(!req.live() && req.wait(|| true).is_none());
        slot.arm(1, offer(8));
        slot.0.lock().unwrap().entry.as_mut().unwrap().confirmed = Instant::now() - UNCONFIRMED;
        assert!(slot.request(1).is_none());
    }
}
