// SPDX-License-Identifier: GPL-2.0-only
//! 仅在 cargo test 编译。内存中的两个剪贴板和宿主响应，串联实际 gate、bridge、ipc、session。
//! 不调用 Win32 剪贴板函数、NPP 宿主、手机、开发映像和签名服务。
use crate::{abi, bridge, demand::PENDING, gate, session as sync};
use crate::{win, wire_tests};
use serde_json::{Value, json};
use std::{cell::RefCell, time::Duration};
use tokio::{
    sync::Notify,
    time::{Instant, sleep, timeout},
};
#[derive(Default)]
struct Board {
    handle: usize,
    revision: u32,
    body: String,
    image: Option<crate::pixels::Bytes>,
    downloads: u32,
    formats: Option<crate::rich::Offer>,
    rendered_text: u32,
    own: bool,
    announced: u32,
    blocked: bool,
    reads: u32,
    last_stream_read: u32,
    writes: u32,
    revoke: bool,
    locked: bool,
}
thread_local! {static PC:RefCell<Board>=RefCell::new(Board::default())}
pub fn interactive() -> crate::Check<()> {
    if PC.with_borrow(|p| p.locked) {
        Err("锁定")
    } else {
        Ok(())
    }
}
pub fn version() -> u32 {
    PC.with_borrow(|p| p.revision)
}
pub fn candidate(_hwnd: usize, expected: u32) -> bool {
    PC.with_borrow(|p| !p.blocked && !p.locked && p.revision == expected && expected != 0)
}
pub fn has_files(_: usize, _: u32) -> bool {
    false
}
pub fn has_picture(hwnd: usize, expected: u32) -> bool {
    candidate(hwnd, expected) && PC.with_borrow(|p| p.image.is_some())
}
pub fn picture_type(hwnd: usize, expected: u32) -> Option<crate::media::Format> {
    has_picture(hwnd, expected).then_some(crate::media::Format::Png)
}
pub fn capture_original(_: usize, _: u32, _: crate::media::Format) -> Option<crate::pixels::Bytes> {
    None
}
pub fn capture_picture(hwnd: usize, expected: u32) -> Option<crate::pixels::Bytes> {
    if !has_picture(hwnd, expected) {
        return None;
    }
    let dib = PC.with_borrow(|p| p.image.clone())?;
    crate::pixels::encode(dib)
}
fn hwnd() -> usize {
    PC.with_borrow(|p| p.handle)
}
pub fn owns(hwnd: usize) -> bool {
    hwnd != 0 && PC.with_borrow(|p| p.own && p.handle == hwnd)
}
pub fn announce_text(hwnd: usize, seq: u32, offer: crate::rich::Offer) -> Option<u32> {
    PC.with_borrow_mut(|p| {
        if p.revision != seq || p.locked || p.revoke {
            return None;
        }
        p.body.clear();
        p.image = None;
        p.blocked = true;
        p.own = true;
        p.revision += 1;
        for t in crate::rich::TARGETS {
            if let Some(c) = offer.choice(t) {
                crate::demand::text(t).arm(hwnd, c)
            }
        }
        Some(p.revision)
    })
}
pub fn announce_picture(hwnd: usize, expected: u32, offer: crate::media::Offer) -> Option<u32> {
    PC.with_borrow_mut(|p| {
        if p.revision != expected || p.locked || p.revoke {
            return None;
        }
        p.image = None;
        p.body.clear();
        p.blocked = true;
        p.own = true;
        p.announced += 1;
        p.revision += 1;
        PENDING.arm(hwnd, offer);
        Some(p.revision)
    })
}
// 用真实的隐藏窗口过程、Windows 消息、WIC 及待发布内存，只替换系统授权和最终发布。
struct Hidden;
static RENDERED: std::sync::Mutex<Option<crate::pixels::Bytes>> = std::sync::Mutex::new(None);
impl win::Renderer for Hidden {
    const LISTEN: bool = false;
    fn allowed(_: usize) -> bool {
        gate::current()
    }
    fn wake() {
        gate::paste_event()
    }
    fn output_text(block: win::TextBlock) -> bool {
        let Some(bytes) = block.sample() else {
            return false;
        };
        let mut slot = RENDERED.lock().unwrap();
        assert!(slot.is_none());
        *slot = Some(bytes);
        true
    }
    fn output(picture: win::Picture) -> bool {
        let Some(bytes) = picture.test_bytes() else {
            return false;
        };
        let mut slot = RENDERED.lock().unwrap();
        assert!(slot.is_none());
        *slot = Some(bytes);
        true
    }
}
async fn render_sample(id: usize) -> Option<crate::pixels::Bytes> {
    use windows_sys::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};
    let target = hwnd();
    let expected = version();
    assert!(RENDERED.lock().unwrap().is_none());
    // 消费者在单独的测试线程等待，防止阻塞单线程设备会话。发布包没有这个消费者。
    tokio::task::spawn_blocking(move || {
        let mut result = 0;
        let ok = unsafe {
            SendMessageTimeoutW(
                target as HWND,
                WM_RENDERFORMAT,
                id,
                0,
                SMTO_BLOCK | SMTO_ABORTIFHUNG,
                3500,
                &mut result,
            )
        };
        assert_ne!(ok, 0, "测试窗口超时")
    })
    .await
    .unwrap();
    let value = RENDERED.lock().unwrap().take()?;
    assert!(expected == version() && bridge::can_render());
    Some(value)
}
async fn paste() -> bool {
    // Windows 接管已成功渲染的表示。后续应用取同一格式不再发 WM_RENDERFORMAT。
    if PC.with_borrow(|p| p.own && p.blocked && p.image.is_some()) {
        return true;
    }
    let Some(dib) = render_sample(17).await else {
        return false;
    };
    PC.with_borrow_mut(|p| {
        p.image = Some(dib);
        p.writes += 1;
        p.revision += 1;
    });
    true
}
fn pattern(seed: u8) -> crate::pixels::Bytes {
    let mut b = vec![0u8; 64];
    for (i, v) in [40u32, 3, 2, 0x180001].into_iter().enumerate() {
        b[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes())
    }
    for (i, ch) in b[40..].iter_mut().enumerate() {
        *ch = (i as u8).wrapping_mul(7).wrapping_add(seed)
    }
    crate::pixels::normalize_owned(crate::pixels::Bytes::new(b)).unwrap()
}
fn image_copy(dib: crate::pixels::Bytes, private: bool) {
    PENDING.cancel(hwnd());
    PC.with_borrow_mut(|p| {
        p.revision += 1;
        p.own = false;
        p.image = Some(dib);
        p.blocked = private;
        p.body.clear()
    });
    gate::copy_event()
}
pub fn capture_text(hwnd: usize, seq: u32) -> Option<zeroize::Zeroizing<String>> {
    if !candidate(hwnd, seq) {
        return None;
    }
    PC.with_borrow_mut(|p| {
        if p.image.is_some() || !sync::valid(&p.body, crate::LIMIT) {
            return None;
        }
        if p.last_stream_read != seq {
            p.reads += 1;
            p.last_stream_read = seq;
        }
        Some(zeroize::Zeroizing::new(p.body.clone()))
    })
}
pub fn text_types(hwnd: usize, seq: u32) -> Option<(bool, bool, bool)> {
    candidate(hwnd, seq).then_some((true, false, false))
}
pub fn with_units<T>(hwnd: usize, seq: u32, f: impl FnOnce(&[u16]) -> Option<T>) -> Option<T> {
    if !candidate(hwnd, seq) {
        return None;
    }
    // 独立版没有 NPP 授权请求。预检、长度计算和多次分块读取属于同一代读取。
    PC.with_borrow_mut(|p| {
        if crate::ipc::local().is_some() && p.last_stream_read != seq {
            p.reads += 1;
            p.last_stream_read = seq;
        }
        f(&p.body.encode_utf16().chain([0]).collect::<Vec<_>>())
    })
}
pub fn style(_: usize, _: u32, _: bool) -> Option<crate::pixels::Bytes> {
    None
}
pub fn capture_rich(hwnd: usize, seq: u32, approved: Option<&str>) -> Option<crate::rich::Text> {
    let plain = if let Some(reply) = approved {
        if !candidate(hwnd, seq) {
            return None;
        }
        PC.with_borrow(|p| {
            crate::rich::matches_broker(reply, &p.body)
                .then(|| zeroize::Zeroizing::new(p.body.clone()))
        })?
    } else {
        capture_text(hwnd, seq)?
    };
    Some(crate::rich::Text {
        plain,
        html: None,
        rtf: None,
    })
}
pub fn publish(_hwnd: usize, expected: u32, text: &str) -> Option<u32> {
    PC.with_borrow_mut(|p| {
        if p.revision != expected || p.locked || p.revoke {
            return None;
        }
        p.writes += 1;
        p.image = None;
        PENDING.cancel(p.handle);
        p.own = true;
        p.body = text.into();
        p.blocked = true;
        p.revision += 1;
        Some(p.revision)
    })
}
pub fn mock_broker(request: &Value) -> Value {
    let seq = request["seq"].as_u64().unwrap();
    assert!(request.get("text").is_none());
    PC.with_borrow_mut(|p| {
        if p.revoke {
            return json!({"do":"reply","ok":false,"error":"permission: clipboard","seq":seq});
        }
        match request["call"].as_str().unwrap() {
            "read_clipboard" => {
                assert!(!p.blocked && !p.locked);
                p.reads += 1;
                json!({"do":"reply","ok":true,"text":String::from_utf16_lossy(&p.body.encode_utf16().take(65536).collect::<Vec<_>>()),"seq":seq})
            }
            "clipboard" => json!({"do":"reply","ok":false,"error":"text is missing","seq":seq}),
            _ => panic!("意外调用"),
        }
    })
}
fn sample(text: &str, private: bool) {
    PENDING.cancel(hwnd());
    PC.with_borrow_mut(|p| {
        p.own = false;
        p.image = None;
        p.body = text.into();
        p.blocked = private;
        p.revision += 1
    });
    gate::copy_event()
}
#[derive(Default)]
struct Mobile {
    state: RefCell<Board>,
    event: Notify,
    reason: std::cell::OnceCell<crate::rich::Skipped>,
    replace_during_fetch: std::cell::Cell<bool>,
    phone_replace_during_fetch: std::cell::Cell<bool>,
    lock_during_fetch: std::cell::Cell<bool>,
}
impl Mobile {
    // 格式与顺序来自 2026-12-18 的备忘录只读诊断，正文和样式为合成样本。
    // 另加一项未知类型时仍应拒绝，不得请求任何正文。
    fn note96(&self, rejected: bool, old_names: bool) {
        use idevice::core_device::{
            PasteboardEntry, PasteboardItem, PasteboardPayload, PasteboardSnapshot,
        };
        let mut labels = vec![
            crate::rich::UTF8,
            "com.apple.notes.richtext",
            "com.apple.webarchive",
            "com.apple.flat-rtfd",
            "iOS rich content paste pasteboard type",
            crate::rich::HTML,
            "net.daringfireball.markdown",
        ];
        if old_names {
            labels.extend([
                "NSStringPboardType",
                "Apple HTML pasteboard type",
                "NeXT RTFD pasteboard type",
                "com.apple.uikit.attributedstring",
            ]);
        }
        if rejected {
            labels.push("unknown.private.test");
        }
        let mut p = self.state.borrow_mut();
        p.revision += 1;
        let meta = PasteboardSnapshot {
            pasteboard_name: Some("general".into()),
            change_count: Some(p.revision.into()),
            items: vec![PasteboardItem {
                index: 0,
                types: labels.iter().map(|v| (*v).to_owned()).collect(),
                data: labels
                    .into_iter()
                    .map(|uti| PasteboardEntry {
                        uti: uti.to_owned(),
                        payload: PasteboardPayload::Promised { size: None },
                    })
                    .collect(),
            }],
        };
        p.image = None;
        p.body = "苹果 96".into();
        p.blocked = rejected;
        // 即使允许双向文件，复合备忘录也不能被 Markdown 文件分支抢走。
        assert!(crate::document::batch(&meta).is_none());
        assert!(crate::document::batch_for(&meta, true).is_none());
        assert!(crate::media::inspect(&meta).is_none());
        p.formats = crate::rich::inspect(&meta);
        assert_eq!(p.formats.is_none(), rejected);
        if rejected {
            let why = crate::rich::skipped_note(&meta).unwrap();
            assert_eq!(
                why.system_type.as_deref(),
                Some("其他附属格式 · 同时有文本、HTML")
            );
            self.reason.set(why).unwrap();
        }
        self.event.notify_one();
    }
    fn image(&self, png: crate::pixels::Bytes, private: bool) {
        let mut p = self.state.borrow_mut();
        p.revision += 1;
        p.image = Some(png);
        p.formats = None;
        p.body.clear();
        p.blocked = private;
        self.event.notify_one()
    }
    fn copy(&self, body: &str, blocked: bool) {
        let mut s = self.state.borrow_mut();
        s.revision += 1;
        s.image = None;
        s.formats = None;
        s.body = body.into();
        s.blocked = blocked;
        self.event.notify_one()
    }
}
impl sync::Phone for &Mobile {
    async fn unlocked(&mut self) -> crate::Result<bool> {
        Ok(!self.state.borrow().locked)
    }
    async fn read(&mut self, limit: Option<usize>) -> crate::Result<sync::Snapshot> {
        if limit.is_none()
            && let Some(offer) = self.offer()
        {
            wire_tests::metadata(offer).await;
        }
        let mut p = self.state.borrow_mut();
        assert!(!p.locked);
        if limit.is_some() {
            p.reads += 1;
            assert!(!p.blocked)
        }
        Ok(sync::Snapshot {
            revision: p.revision as i64,
            candidate: !p.blocked,
            text: limit.map(|_| zeroize::Zeroizing::new(p.body.clone())),
        })
    }
    async fn write(&mut self, text: &str) -> crate::Result<()> {
        let mut p = self.state.borrow_mut();
        assert!(!p.locked);
        p.revision += 1;
        p.writes += 1;
        p.body = text.into();
        p.image = None;
        p.blocked = false;
        Ok(())
    }
    async fn write_requested(&mut self, selection: crate::outgoing::Selection) -> bool {
        use crate::body::{CHUNK, Source};
        let mut source = selection.open();
        let part = source.parts()[0];
        assert_eq!(part.uti, crate::rich::UTF8);
        assert!(source.declared(part).is_none());
        source.start(part).await.unwrap();
        let mut buf = vec![0; source.length(part).unwrap()];
        for (i, b) in buf.chunks_mut(CHUNK).enumerate() {
            source.read(part, i * CHUNK, b).await.unwrap();
        }
        source.finish(part).await.unwrap();
        self.write(std::str::from_utf8(&buf).unwrap()).await.is_ok()
    }
    fn skipped_note(&self) -> Option<&crate::rich::Skipped> {
        self.reason.get().filter(|_| self.state.borrow().blocked)
    }
    fn text_offer(&self) -> Option<crate::rich::Offer> {
        self.state.borrow().formats
    }
    async fn fetch_text(
        &mut self,
        choice: crate::rich::Choice,
        live: impl Fn() -> bool,
    ) -> Option<crate::pixels::Bytes> {
        if !live() || self.text_offer() != Some(choice.offer) {
            return None;
        }
        self.state.borrow_mut().rendered_text += 1;
        if self.state.borrow().body == "苹果 96" {
            let bytes = match choice.source.uti {
                crate::rich::HTML => {
                    let body = r#"<html><head><style>span.s1 {font-weight: bold; font-style: italic; text-decoration: underline}</style></head><body><span class="s1">苹果 96</span></body></html>"#;
                    [0xfeff]
                        .into_iter()
                        .chain(body.encode_utf16())
                        .flat_map(u16::to_le_bytes)
                        .collect()
                }
                crate::rich::UTF8 => "苹果 96".as_bytes().to_vec(),
                _ => panic!("不应索取伴随项"),
            };
            return crate::rich::prepare(choice, crate::pixels::Bytes::new(bytes));
        }
        let raw = match choice.source.uti {
            crate::rich::HTML => "<b>中文🍎</b><script>NO</script>".as_bytes(),
            crate::rich::RTF => br"{\rtf1\ansi{\b Apple}}",
            _ => "  中文🍎\r\n".as_bytes(),
        };
        crate::rich::prepare(choice, crate::pixels::Bytes::new(raw.to_vec()))
    }
    fn supports_images(&self) -> bool {
        true
    }
    fn offer(&self) -> Option<crate::media::Offer> {
        let p = self.state.borrow();
        if p.blocked || p.locked {
            return None;
        }
        Some(crate::media::Offer {
            revision: p.revision as i64,
            format: crate::media::Format::Png,
            size: Some(p.image.as_ref()?.len()),
        })
    }
    async fn fetch(
        &mut self,
        offer: crate::media::Offer,
    ) -> crate::Result<Option<crate::pixels::Bytes>> {
        assert_eq!(self.offer(), Some(offer));
        let original = {
            let mut p = self.state.borrow_mut();
            assert!(!p.blocked && !p.locked);
            p.downloads += 1;
            if self.replace_during_fetch.replace(false) {
                sample("Windows 新内容优先", true)
            }
            let original = p.image.clone();
            if self.phone_replace_during_fetch.replace(false) {
                p.revision += 1;
                p.blocked = true;
                p.image = None;
                self.event.notify_one();
            }
            if self.lock_during_fetch.replace(false) {
                p.locked = true
            }
            original.unwrap()
        };
        wire_tests::fetch(offer, &original).await
    }
    async fn put_png(&mut self, png: &[u8]) -> crate::Result<()> {
        let payload = wire_tests::immediate_set(png).await;
        let mut p = self.state.borrow_mut();
        assert!(!p.locked);
        p.revision += 1;
        p.writes += 1;
        p.body.clear();
        p.image = Some(payload);
        p.blocked = false;
        Ok(())
    }
    async fn changed(&mut self) {
        self.event.notified().await
    }
}
async fn wait_until(f: impl Fn() -> bool) {
    timeout(Duration::from_secs(4), async {
        while !f() {
            sleep(Duration::from_millis(1)).await
        }
    })
    .await
    .expect("双向测试超时");
}
// 仅合成回放启用。CPU 含同进程的手机、宿主替身和断言，百分比按一个逻辑核计算。
struct Meter {
    start: Instant,
    cpu: u64,
}
impl Meter {
    fn cpu() -> u64 {
        use windows_sys::Win32::{
            Foundation::FILETIME,
            System::Threading::{GetCurrentProcess, GetProcessTimes},
        };
        let (mut created, mut exit, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        // SAFETY: 四块互不重叠的可写缓冲区，当前进程的伪句柄无需关闭。
        assert_ne!(
            unsafe {
                GetProcessTimes(
                    GetCurrentProcess(),
                    &mut created,
                    &mut exit,
                    &mut kernel,
                    &mut user,
                )
            },
            0
        );
        let ticks = |t: FILETIME| ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64;
        ticks(kernel) + ticks(user)
    }
    fn begin() -> Self {
        Self {
            start: Instant::now(),
            cpu: Self::cpu(),
        }
    }
    async fn pace(&self, step: u32, gap_ms: u64) {
        if gap_ms > 0 {
            tokio::time::sleep_until(self.start + Duration::from_millis(gap_ms) * step).await;
        }
    }
    fn report(&self, mode: &str) {
        let wall = self.start.elapsed().as_secs_f64();
        let ms = (Self::cpu() - self.cpu) as f64 / 10000.0;
        std::println!(
            "{mode}，用时 {wall:.3} 秒，CPU {ms:.2} 毫秒，单核 {:.4}%",
            ms / (wall * 10.0)
        )
    }
}
#[test]
fn duplex() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static TRUST: AtomicBool = AtomicBool::new(true);
    let desktop = std::env::var_os("NEKOCLIP_DESKTOP_REPLAY").is_some();
    if desktop {
        assert!(crate::ipc::install(crate::ipc::LocalHost {
            status: |_, _, _| {},
            permitted: || TRUST.load(Ordering::Acquire),
            start_files: || panic!("纯图片回放不能创建 OLE 线程"),
            stop_files: || {},
        }));
    }
    gate::init(Default::default());
    gate::apply(gate::Command::Config(true));
    let flags = gate::begin(gate::plan()).unwrap();
    // 与 run::stream 相同的会话边界，避免把每个样本都测成 COM 冷启动。
    let _codecs = crate::pixels::CodecSession::begin();
    let window = win::Listener::with::<Hidden>().expect("创建隐藏测试窗口");
    PC.with_borrow_mut(|p| p.handle = window.handle());
    bridge::attach(window.handle());
    sample("未授权的电脑旧内容", false);
    let mobile = Mobile::default();
    mobile.copy("旧的手机内容", false);
    let mut phone = &mobile;
    let rounds = if std::env::var_os("NEKOCLIP_LONG_REPLAY").is_some() {
        100
    } else {
        3
    };
    abi::runtime().unwrap().block_on(async {
        let flow = sync::run(&mut phone, &flags, crate::run::config(), bridge::host);
        let inject = async {
            sleep(Duration::from_millis(50)).await;
            assert_eq!(mobile.state.borrow().reads, 0);
            PC.with_borrow(|p| assert_eq!((p.reads, p.writes), (0, 0)));
            if let Some(secs) = std::env::var("NEKOCLIP_MEASURE_SECONDS")
                .ok()
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|n| (1..=300).contains(n))
            {
                let idle = Meter::begin();
                sleep(Duration::from_secs(secs)).await;
                idle.report("模拟已连接空闲");
            }
            sample("私密", true);
            sleep(Duration::from_millis(35)).await;
            mobile.copy("带私密标记", true);
            sleep(Duration::from_millis(35)).await;
            assert_eq!(mobile.state.borrow().reads, 0);
            PC.with_borrow(|p| assert_eq!((p.reads, p.writes), (0, 0)));
            // 真正同时发生的本机复制和手机复制保留各自内容，不允许新旧串写。
            sample("电脑同时复制", false);
            mobile.copy("手机同时复制", false);
            sleep(Duration::from_millis(60)).await;
            PC.with_borrow(|p| {
                assert_eq!(p.body, "电脑同时复制");
                assert_eq!((p.reads, p.writes), (0, 0));
            });
            assert_eq!(mobile.state.borrow().body, "手机同时复制");
            assert_eq!(mobile.state.borrow().writes, 0);
            // 只调整合成事件的注入时间，调用的同步逻辑和授权限速保持原样。
            let gap_ms = std::env::var("NEKOCLIP_COPY_GAP")
                .ok()
                .and_then(|raw| raw.parse::<u64>().ok())
                .filter(|ms| *ms <= 1000)
                .unwrap_or(0);
            let text_meter = Meter::begin();
            let mut pc_us = Vec::new();
            let mut phone_us = Vec::new();
            for i in 0..rounds {
                text_meter.pace(i * 2 + 1, gap_ms).await;
                let to_pc = if i == 1 {
                    "a".repeat(262_147)
                } else {
                    format!("\t  手机\r\n🍎 {i}   ")
                };
                let start = Instant::now();
                mobile.copy(&to_pc, false);
                wait_until(|| PC.with_borrow(|p| p.body == to_pc && p.blocked)).await;
                pc_us.push(start.elapsed().as_micros());
                let before=version();
                for _ in 0..3 { PC.with_borrow(|p|assert_eq!(p.body,to_pc)); }
                assert_eq!(version(),before);
                gate::copy_event(); // 延迟到达的回写通知不应引发反向提交。
                sleep(Duration::from_millis(3)).await;
                assert_eq!(mobile.state.borrow().writes, i);
                text_meter.pace(i * 2 + 2, gap_ms).await;
                let to_phone = if i == 1 {
                    "羡".repeat(82_129)
                } else {
                    format!("  中文👩‍💻\r\n电脑 {i} \t ")
                };
                let start = Instant::now();
                sample("很快失效的复制 A", false);
                sample("很快失效的复制 B", false);
                sample(&to_phone, false);
                wait_until(|| mobile.state.borrow().body == to_phone).await;
                phone_us.push(start.elapsed().as_micros());
                for _ in 0..3 { assert_eq!(mobile.state.borrow().body,to_phone); }
                assert_eq!(mobile.state.borrow().writes, i + 1);
                PC.with_borrow(|p| assert_eq!((p.reads, p.writes), (i + 1, i + 1)));
            }
            text_meter.report("双向文字");
            pc_us.sort_unstable();
            phone_us.sort_unstable();
            let idx = pc_us.len() * 95;
            let idx = idx.div_ceil(100) - 1;
            let mid = pc_us.len().div_ceil(2) - 1;
            let percentiles = |series: &[u128]| {
                format!(
                    "{:.3}/{:.3}",
                    series[mid] as f64 / 1000.0,
                    series[idx] as f64 / 1000.0
                )
            };
            std::println!(
                "{}模拟每方向 {rounds} 次，应用循环 P50/P95 电脑接收 {} ms，手机接收 {} ms",
                if desktop {
                    "独立版"
                } else {
                    "插件含限速"
                },
                percentiles(&pc_us),
                percentiles(&phone_us)
            );
            // 手机锁屏时生成的内容不读取，解锁后重新设基线。
            mobile.state.borrow_mut().locked = true;
            mobile.copy("锁屏内容", false);
            sleep(Duration::from_millis(50)).await;
            mobile.state.borrow_mut().locked = false;
            mobile.event.notify_one();
            sleep(Duration::from_millis(80)).await;
            PC.with_borrow(|p| assert_eq!(p.writes, rounds));
            // 首次启动后的双向 PNG。通过真实 Windows 编解码器，剪贴板、传输和宿主应答为内存替身。
            let first = pattern(29);
            image_copy(first.clone(), true);
            sleep(Duration::from_millis(60)).await;
            mobile.image(crate::pixels::encode(first.clone()).unwrap(), true);
            sleep(Duration::from_millis(60)).await;
            assert_eq!(mobile.state.borrow().downloads, 0);
            assert_eq!(mobile.state.borrow().writes, rounds);
            // 不粘贴、替换、锁屏不会下载。先放入两份新内容，再令手机锁屏。
            for n in 1..=2 {
                mobile.image(crate::pixels::encode(pattern(n as u8)).unwrap(), false);
                wait_until(|| PC.with_borrow(|p| p.announced == n)).await;
                assert!(PENDING.armed(hwnd()));
                gate::paste_event(); // 只唤醒，没有格式请求
                sleep(Duration::from_millis(25)).await;
                assert_eq!(mobile.state.borrow().downloads, 0);
            }
            mobile.state.borrow_mut().locked = true;
            mobile.event.notify_one();
            wait_until(|| !PENDING.armed(hwnd())).await;
            assert!(!paste().await);
            mobile.state.borrow_mut().locked = false;
            mobile.event.notify_one();
            sleep(Duration::from_millis(70)).await;
            assert_eq!(mobile.state.borrow().downloads, 0);
            mobile.replace_during_fetch.set(true);
            mobile.image(crate::pixels::encode(first.clone()).unwrap(), false);
            wait_until(|| PENDING.armed(hwnd())).await;
            assert!(!paste().await);
            assert_eq!(mobile.state.borrow().downloads, 1);
            assert_eq!(PC.with_borrow(|p| p.writes), rounds);
            assert!(PC.with_borrow(|p| p.body == "Windows 新内容优先"));
            sleep(Duration::from_millis(70)).await;
            mobile.image(crate::pixels::Bytes::new(vec![1, 2, 3]), false);
            wait_until(|| PENDING.armed(hwnd())).await;
            assert!(!paste().await);
            assert_eq!(mobile.state.borrow().downloads, 2);
            assert_eq!(PC.with_borrow(|p| p.writes), rounds);
            let image_meter = Meter::begin();
            let mut picture_pc = Vec::new();
            let mut picture_phone = Vec::new();
            for i in 0..rounds {
                image_meter.pace(i * 2 + 1, gap_ms).await;
                let sent = pattern(i as u8);
                let png = crate::pixels::encode(sent.clone()).unwrap();
                let before = PC.with_borrow(|p| p.announced);
                mobile.image(png, false);
                wait_until(|| PC.with_borrow(|p| p.announced > before)).await;
                assert_eq!(mobile.state.borrow().downloads, 2 + i);
                let start = Instant::now();
                if i == 0 {
                    gate::copy_event()
                } // 与取图合并的迟到通知不能吞掉真实请求。
                assert!(paste().await);
                assert!(!PENDING.armed(hwnd()));
                wait_until(|| PC.with_borrow(|p| p.image.as_ref() == Some(&sent) && p.blocked))
                    .await;
                picture_pc.push(start.elapsed().as_micros());
                let old_version=version();
                for _ in 0..3 {assert!(paste().await);}
                assert_eq!(old_version,version());
                assert_eq!(mobile.state.borrow().downloads,3+i);
                gate::copy_event();
                sleep(Duration::from_millis(15)).await;
                assert_eq!(mobile.state.borrow().writes, rounds + i);
                image_meter.pace(i * 2 + 2, gap_ms).await;
                let next = pattern(111 + i as u8);
                let start = Instant::now();
                image_copy(pattern(7), false);
                image_copy(next.clone(), false);
                wait_until(|| mobile.state.borrow().writes == rounds + i + 1).await;
                picture_phone.push(start.elapsed().as_micros());
                let png = mobile.state.borrow().image.clone().unwrap();
                assert_eq!(crate::pixels::decode(&png, false).unwrap(), next);
                for _ in 0..3 {assert_eq!(mobile.state.borrow().image.as_ref(),Some(&png));}
                mobile.event.notify_one();
                sleep(Duration::from_millis(12)).await;
                assert_eq!(mobile.state.borrow().downloads, 3 + i);
            }
            image_meter.report("双向图片");
            picture_pc.sort_unstable();
            picture_phone.sort_unstable();
            std::println!(
                "内存图片每向 {rounds} 次，P50/P95 电脑按需取图 {} ms，手机接收 {} ms",
                percentiles(&picture_pc),
                percentiles(&picture_phone)
            );
            assert_eq!(PC.with_borrow(|p| p.writes), rounds * 2);
            mobile.state.borrow_mut().locked = true;
            mobile.image(crate::pixels::encode(pattern(68)).unwrap(), false);
            sleep(Duration::from_millis(60)).await;
            mobile.state.borrow_mut().locked = false;
            mobile.event.notify_one();
            sleep(Duration::from_millis(65)).await;
            assert_eq!(mobile.state.borrow().downloads, 2 + rounds);
            mobile.phone_replace_during_fetch.set(true);
            mobile.image(crate::pixels::encode(pattern(71)).unwrap(), false);
            wait_until(|| PENDING.armed(hwnd())).await;
            assert!(!paste().await);
            assert_eq!(mobile.state.borrow().downloads, 3 + rounds);
            sleep(Duration::from_millis(80)).await;
            mobile.lock_during_fetch.set(true);
            mobile.image(crate::pixels::encode(pattern(72)).unwrap(), false);
            wait_until(|| PENDING.armed(hwnd())).await;
            assert!(!paste().await);
            assert_eq!(mobile.state.borrow().downloads, 4 + rounds);
            assert!(mobile.state.borrow().locked);
            mobile.state.borrow_mut().locked = false;
            mobile.event.notify_one();
            sleep(Duration::from_millis(85)).await;
            assert!(!paste().await);
            // 真实隐藏窗口的 WM_RENDERFORMAT，三个消费者各取一种表示。发布回调只保存合成内存。
            {
                use crate::rich;
                use idevice::core_device::{
                    PasteboardEntry, PasteboardItem, PasteboardPayload, PasteboardSnapshot,
                };
                let types = vec![
                    rich::HTML.to_string(),
                    rich::RTF.to_string(),
                    rich::UTF8.to_string(),
                ];
                let data = types
                    .iter()
                    .map(|uti| PasteboardEntry {
                        uti: uti.clone(),
                        payload: PasteboardPayload::Promised { size: None },
                    })
                    .collect();
                let mut p = mobile.state.borrow_mut();
                p.image = None;
                p.revision += 1;
                p.formats = rich::inspect(&PasteboardSnapshot {
                    pasteboard_name: None,
                    change_count: Some(p.revision.into()),
                    items: vec![PasteboardItem {
                        index: 0,
                        types,
                        data,
                    }],
                });
                assert!(p.formats.is_some());
                // 已处理过的 Windows 更新通知可能与新的手机复制在同一轮唤醒。
                // 本地版本和所有者没有改变，仍应能按需取到这一代的各个表示。
                gate::copy_event();
                mobile.event.notify_one()
            }
            use crate::rich::Target;
            wait_until(|| crate::demand::text(Target::Plain).armed(hwnd())).await;
            assert_eq!(mobile.state.borrow().rendered_text, 0);
            for (i, t) in [Target::Html, Target::Plain, Target::Rtf]
                .into_iter()
                .enumerate()
            {
                let data = render_sample(win::test_format(t) as usize).await.unwrap();
                match t {
                    Target::Html => assert_eq!(
                        crate::markup::from_windows(&data).unwrap().as_slice(),
                        "<b>中文🍎</b>".as_bytes()
                    ),
                    Target::Rtf => assert_eq!(*crate::markup::plain_rtf(data).unwrap(), b"Apple"),
                    Target::Plain => {
                        let units: Vec<_> = data
                            .as_chunks::<2>()
                            .0
                            .iter()
                            .copied()
                            .map(u16::from_le_bytes)
                            .take_while(|u| *u != 0)
                            .collect();
                        assert_eq!(String::from_utf16(&units).unwrap(), "  中文🍎\r\n")
                    }
                }
                assert_eq!(mobile.state.borrow().rendered_text, i as u32 + 1);
                assert!(!crate::demand::text(t).armed(hwnd()));
            }
            // 即使拒绝提示可交互，也不能请求正文、覆盖本机或遗留上一项的渲染请求。
            let baseline = version();
            let reads = mobile.state.borrow().reads;
            mobile.note96(true, true);
            wait_until(|| crate::ipc::test_note_status(desktop)).await;
            assert_eq!(version(), baseline);
            assert!(!crate::demand::TEXTS.iter().any(|t| t.armed(hwnd())));
            assert_eq!(mobile.state.borrow().reads, reads);
            assert_eq!(mobile.state.borrow().rendered_text, 3);
            if !desktop {
                crate::ipc::receive(json!({"do":"ui_action","source":"other","id":"note_format"}));
                assert!(crate::ipc::test_note_status(false));
                crate::ipc::receive(json!({"do":"ui_action","source":"bar","id":"note_format"}));
                assert!(!crate::ipc::test_note_status(false));
            }
            // 某些消费者完成延迟读取后，系统会在所有者没变的情况下再递增序号。
            // 这条旧通知与下一次复制合并，不能冒充一次新的本地复制。
            PC.with_borrow_mut(|p| {
                assert!(p.own);
                p.revision += 1;
            });
            gate::copy_event();
            mobile.note96(false, false);
            wait_until(|| crate::demand::text(Target::Html).armed(hwnd())).await;
            assert!(crate::demand::text(Target::Plain).armed(hwnd()));
            assert!(!crate::demand::text(Target::Rtf).armed(hwnd()));
            assert_eq!(mobile.state.borrow().rendered_text, 3);
            let html = render_sample(win::test_format(Target::Html) as usize)
                .await
                .unwrap();
            let html = crate::markup::from_windows(&html).unwrap();
            let content = std::str::from_utf8(&html).unwrap();
            assert_eq!(content, r#"<span style="font-weight:bold;font-style:italic;text-decoration:underline;">苹果 96</span>"#);
            let bytes = render_sample(win::test_format(Target::Plain) as usize)
                .await
                .unwrap();
            let expected: Vec<_> = "苹果 96"
                .encode_utf16()
                .chain([0])
                .flat_map(u16::to_le_bytes)
                .collect();
            assert_eq!(bytes.as_slice(), expected.as_slice());
            assert_eq!(mobile.state.borrow().rendered_text, 5);
            // 同一个样本并列新旧名称，顺序改为记事本优先，核对两份内容均来自现代公开类型。
            mobile.note96(false, true);
            wait_until(|| crate::demand::text(Target::Plain).armed(hwnd())).await;
            assert_eq!(mobile.state.borrow().rendered_text, 5);
            let plain = render_sample(win::test_format(Target::Plain) as usize)
                .await
                .unwrap();
            assert_eq!(plain.as_slice(), expected.as_slice());
            let rich = render_sample(win::test_format(Target::Html) as usize)
                .await
                .unwrap();
            assert_eq!(
                crate::markup::from_windows(&rich).unwrap().as_slice(),
                html.as_slice()
            );
            assert_eq!(mobile.state.borrow().rendered_text, 7);
            assert_eq!(mobile.state.borrow().reads, reads);
            mobile.image(crate::pixels::encode(pattern(73)).unwrap(), false);
            wait_until(|| PENDING.armed(hwnd())).await;
            if desktop {
                TRUST.store(false, Ordering::Release);
                gate::cancel_active();
            } else {
                PC.with_borrow_mut(|p| p.revoke = true);
            }
            assert!(!paste().await);
            assert_eq!(mobile.state.borrow().downloads, 4 + rounds);
            wait_until(|| !gate::current()).await;
        };
        std::println!(
            "离线会话 Future {} 字节，事件脚本 {} 字节",
            std::mem::size_of_val(&flow),
            std::mem::size_of_val(&inject)
        );
        let (outcome, _) = tokio::join!(Box::pin(flow), Box::pin(inject));
        assert!(outcome.is_err() || !gate::current());
        assert_eq!(bridge::fault().is_some(), !desktop);
        PC.with_borrow(|p| assert_eq!(p.writes, rounds * 2));
        gate::quit();
    })
}
