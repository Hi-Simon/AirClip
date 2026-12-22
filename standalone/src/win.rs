// SPDX-License-Identifier: GPL-2.0-only
//! 把变更消息与正文处理分离。只有当前入口明确授权时才取 CF_UNICODETEXT。
use crate::{
    LIMIT,
    demand::PENDING,
    gate, interactive,
    media::{Format, Offer},
};
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
    sync::{Arc, mpsc::sync_channel},
    thread,
    time::Duration,
};
use windows_sys::{
    Win32::{
        Foundation::{GlobalFree, HGLOBAL, HWND, WAIT_OBJECT_0},
        System::{
            DataExchange::*,
            Memory::*,
            RemoteDesktop::*,
            Threading::{CreateEventW, INFINITE, SetEvent},
        },
        UI::{
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
    core::w,
};
use zeroize::{Zeroize, Zeroizing};
const TEXT: u32 = 13;
const DROP: u32 = 15;
const BITMAP: u32 = 2;
const DIB: u32 = 8;
pub fn version() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}
pub(crate) fn file_marker() -> u32 {
    unsafe { RegisterClipboardFormatW(w!("NekoClip.Files.2")) }
}
pub(crate) fn owns_file(pid: u32, marker: u32) -> bool {
    let mut actual = 0;
    unsafe {
        let w = GetClipboardOwner();
        !w.is_null()
            && GetWindowThreadProcessId(w, &mut actual) != 0
            && actual == pid
            && marker != 0
            && IsClipboardFormatAvailable(marker) != 0
    }
}
fn allowed() -> bool {
    gate::current() && interactive().is_ok()
}

const DIBV5: u32 = 17;
pub fn owns(hwnd: usize) -> bool {
    hwnd != 0 && unsafe { GetClipboardOwner() == hwnd as HWND }
}

// 同步发送的 WM_RENDERFORMAT 不一定经过 GetMessage 的返回值，使用窗口过程接收。
// 离线沙箱用相同的窗口和 WIC 路径，替换最后的系统提交，绝不接触用户正文。
pub trait Renderer: Send + 'static {
    const LISTEN: bool;
    fn allowed(hwnd: usize) -> bool;
    fn wake();
    fn output(picture: Picture) -> bool;
    fn output_text(block: TextBlock) -> bool;
}
pub(crate) struct Native;
impl Renderer for Native {
    const LISTEN: bool = true;
    fn allowed(hwnd: usize) -> bool {
        allowed() && owns(hwnd)
    }
    fn wake() {
        gate::paste_event()
    }
    fn output_text(block: TextBlock) -> bool {
        block.0.publish(block.1)
    }
    fn output(picture: Picture) -> bool {
        // Windows 的请求者已经持有剪贴板，这里严禁再次 OpenClipboard 或 EmptyClipboard。
        picture.0.publish(DIBV5)
    }
}
fn render<R: Renderer>(hwnd: usize, requested: u32) {
    if !R::allowed(hwnd) {
        return;
    }
    let Some(req) = PENDING.request_format(hwnd, requested == DIBV5) else {
        return;
    };
    R::wake();
    let Some(bytes) = req.wait(|| R::allowed(hwnd)) else {
        return;
    };
    let format = req.offer.format;
    let accepted = if requested == DIBV5 {
        let picture = if format.native() {
            let Some(d) = crate::pixels::Decoder::with_codec(&bytes, format.codec()) else {
                req.unsupported_preview();
                return;
            };
            Block::fill(d.len, |dst| d.render(dst)).map(Picture)
        } else {
            prepare_picture(&bytes, format == Format::Jpeg)
        };
        drop(bytes);
        picture.is_some_and(|p| req.live() && R::allowed(hwnd) && R::output(p))
    } else if format.native() && formats().is_some_and(|f| f.ids(format).contains(&requested)) {
        let Some(len) = crate::pixels::encoded_length(&bytes, format.codec()) else {
            return;
        };
        let Some(raw) = Block::new(&bytes[..len]) else {
            return;
        };
        drop(bytes);
        req.live() && R::allowed(hwnd) && R::output_text(TextBlock(raw, requested))
    } else {
        false
    };
    if accepted {
        // 系统持有已提交的格式，后续粘贴不再经过本函数。其他表示仍可按需渲染。
        if format.native() {
            req.next_format();
        } else {
            req.complete();
        }
    }
}
fn text_id(f: Formats, target: crate::rich::Target) -> u32 {
    use crate::rich::Target::*;
    match target {
        Plain => TEXT,
        Html => f.html,
        Rtf => f.rtf,
    }
}
pub struct TextBlock(Block, u32);
#[cfg(test)]
impl TextBlock {
    pub fn sample(self) -> Option<crate::pixels::Bytes> {
        let mem = self.0.0;
        // 此内存尚未登记到系统。测试只复制本进程新建的内存块。
        unsafe {
            let n = GlobalSize(mem);
            let data = GlobalLock(mem).cast::<u8>();
            if data.is_null() {
                return None;
            }
            let out = std::slice::from_raw_parts(data, n).to_vec();
            GlobalUnlock(mem);
            Some(crate::pixels::Bytes::new(out))
        }
    }
}
#[cfg(test)]
pub fn test_format(t: crate::rich::Target) -> u32 {
    text_id(formats().unwrap(), t)
}
fn render_text<R: Renderer>(hwnd: usize, fmt: u32) -> Option<()> {
    use crate::rich::{TARGETS, Target};
    let f = formats()?;
    let target = TARGETS.into_iter().find(|&t| text_id(f, t) == fmt)?;
    if !R::allowed(hwnd) {
        return None;
    }
    let req = crate::demand::text(target).request(hwnd)?;
    R::wake();
    let content = req.wait(|| R::allowed(hwnd))?;
    let block = match target {
        Target::Plain => encode(std::str::from_utf8(&content).ok()?)?,
        Target::Html => Block::new(&crate::markup::to_windows(&content)?)?,
        Target::Rtf => Block::fill(content.len().checked_add(1)?, |p| {
            p[..content.len()].copy_from_slice(&content);
            Some(())
        })?,
    };
    if req.live() && R::allowed(hwnd) && R::output_text(TextBlock(block, fmt)) {
        req.complete();
        Some(())
    } else {
        None
    }
}
unsafe extern "system" fn dispatch<R: Renderer>(
    hwnd: HWND,
    msg: u32,
    wp: usize,
    lp: isize,
    _id: usize,
    _data: usize,
) -> isize {
    match msg {
        // 会话消息既可能直接送入窗口过程，也可能在消息队列中到达。
        WM_WTSSESSION_CHANGE
            if R::LISTEN
                && matches!(
                    wp as u32,
                    WTS_SESSION_LOCK
                        | WTS_SESSION_LOGOFF
                        | WTS_CONSOLE_DISCONNECT
                        | WTS_REMOTE_DISCONNECT
                ) =>
        {
            let _ = std::panic::catch_unwind(|| {
                crate::demand::cancel(hwnd as usize);
                gate::cancel_active();
            });
            0
        }
        WM_CLIPBOARDUPDATE if R::LISTEN => {
            let _ = std::panic::catch_unwind(|| {
                if unsafe { GetClipboardOwner() } != hwnd {
                    crate::demand::cancel(hwnd as usize);
                    gate::copy_event();
                }
            });
            0
        }
        WM_RENDERFORMAT
            if wp == DIBV5 as usize
                || formats().is_some_and(|f| f.original.contains(&(wp as u32))) =>
        {
            let _ = std::panic::catch_unwind(|| render::<R>(hwnd as usize, wp as u32));
            0
        }
        WM_RENDERFORMAT => {
            let _ = std::panic::catch_unwind(|| render_text::<R>(hwnd as usize, wp as u32));
            0
        }
        WM_RENDERALLFORMATS | WM_DESTROYCLIPBOARD => {
            // 关闭、替换时宁可丢掉未取的描述，也不在用户退出后补拉手机内容。
            let _ = std::panic::catch_unwind(|| crate::demand::cancel(hwnd as usize));
            0
        }
        _ => unsafe { DefSubclassProc(hwnd, msg, wp, lp) },
    }
}
pub struct Listener {
    handle: usize,
    stop: Arc<OwnedHandle>,
    thread: Option<thread::JoinHandle<()>>,
}
impl Listener {
    pub fn start() -> Option<Self> {
        Self::with::<Native>()
    }
    pub fn with<R: Renderer>() -> Option<Self> {
        // 退出信号与系统消息队列分离。即使剪贴板通知积压，也能可靠撤销监听。
        let raw = unsafe { CreateEventW(null(), 1, 0, null()) };
        if raw.is_null() {
            return None;
        }
        // SAFETY: CreateEventW 非空时由本次监听唯一接管。
        let stop = Arc::new(unsafe { OwnedHandle::from_raw_handle(raw) });
        let stopped = stop.clone();
        let (tx, rx) = sync_channel(1);
        let thread = thread::Builder::new()
            .name("clipboard".into())
            .spawn(move || {
                let _codecs = crate::pixels::CodecSession::begin();
                // SAFETY: 窗口的创建、消息分发和销毁都在这一线程。其他线程仅借用句柄。
                unsafe {
                    let hwnd = CreateWindowExW(
                        0,
                        w!("STATIC"),
                        null(),
                        0,
                        0,
                        0,
                        0,
                        0,
                        HWND_MESSAGE,
                        null_mut(),
                        null_mut(),
                        null(),
                    );
                    if hwnd.is_null() {
                        return;
                    }
                    if SetWindowSubclass(hwnd, Some(dispatch::<R>), 1, 0) == 0 {
                        DestroyWindow(hwnd);
                        return;
                    }
                    if R::LISTEN && AddClipboardFormatListener(hwnd) == 0 {
                        RemoveWindowSubclass(hwnd, Some(dispatch::<R>), 1);
                        DestroyWindow(hwnd);
                        return;
                    }
                    let wts = R::LISTEN && WTSRegisterSessionNotification(hwnd, 0) != 0;
                    let mut msg = MSG::default();
                    if tx.send(hwnd as usize).is_ok() {
                        let events = [stopped.as_raw_handle()];
                        'messages: while MsgWaitForMultipleObjectsEx(
                            1,
                            events.as_ptr(),
                            INFINITE,
                            QS_ALLINPUT,
                            MWMO_INPUTAVAILABLE,
                        ) == WAIT_OBJECT_0 + 1
                        {
                            for _ in 0..32 {
                                if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) == 0 {
                                    break;
                                }
                                if msg.message == WM_QUIT {
                                    break 'messages;
                                }
                                TranslateMessage(&msg);
                                DispatchMessageW(&msg);
                            }
                        }
                    }
                    if wts {
                        WTSUnRegisterSessionNotification(hwnd);
                    }
                    crate::demand::cancel(hwnd as usize);
                    if R::LISTEN {
                        RemoveClipboardFormatListener(hwnd);
                    }
                    RemoveWindowSubclass(hwnd, Some(dispatch::<R>), 1);
                    DestroyWindow(hwnd);
                }
                if R::LISTEN {
                    gate::cancel_active();
                }
            })
            .ok()?;
        let handle = rx.recv().ok()?;
        Some(Self {
            handle,
            stop,
            thread: Some(thread),
        })
    }
    pub fn handle(&self) -> usize {
        self.handle
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        crate::demand::cancel(self.handle);
        // SAFETY: 线程和调用方分别持有事件引用。先发信号，后等待独占资源释放。
        unsafe { SetEvent(self.stop.as_raw_handle()) };
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
#[derive(Clone, Copy)]
struct Formats {
    origin: u32,
    private: u32,
    history: u32,
    cloud: u32,
    png: u32,
    mime_png: u32,
    jpeg: [u32; 3],
    original: [u32; 6],
    html: u32,
    rtf: u32,
    ignore: [u32; 6],
    virtual_files: [u32; 3],
    drop_effect: u32,
}
impl Formats {
    fn ids(&self, kind: Format) -> &[u32] {
        match kind {
            Format::Gif => &self.original[..2],
            Format::Heic => &self.original[2..4],
            Format::Heif => &self.original[4..6],
            _ => &[],
        }
    }
    fn pictures(self) -> [u32; 14] {
        let [jfif, jpeg, mime_jpeg] = self.jpeg;
        let [gif, mime_gif, heic, mime_heic, heif, mime_heif] = self.original;
        [
            self.png,
            self.mime_png,
            jfif,
            jpeg,
            mime_jpeg,
            17,
            8,
            2,
            gif,
            mime_gif,
            heic,
            mime_heic,
            heif,
            mime_heif,
        ]
    }
    fn new() -> Option<Self> {
        // 注册失败也必须拒绝分享，否则可能漏掉来源程序设置的隐私标记。
        let register = |name| {
            let fmt = unsafe { RegisterClipboardFormatW(name) };
            (fmt != 0).then_some(fmt)
        };
        Some(Self {
            origin: register(w!("NekoClip.RemoteText.v1"))?,
            private: register(w!("ExcludeClipboardContentFromMonitorProcessing"))?,
            history: register(w!("CanIncludeInClipboardHistory"))?,
            cloud: register(w!("CanUploadToCloudClipboard"))?,
            png: register(w!("PNG"))?,
            mime_png: register(w!("image/png"))?,
            jpeg: [
                register(w!("JFIF"))?,
                register(w!("JPEG"))?,
                register(w!("image/jpeg"))?,
            ],
            original: [
                register(w!("GIF"))?,
                register(w!("image/gif"))?,
                register(w!("HEIC"))?,
                register(w!("image/heic"))?,
                register(w!("HEIF"))?,
                register(w!("image/heif"))?,
            ],
            html: register(w!("HTML Format"))?,
            rtf: register(w!("Rich Text Format"))?,
            ignore: [
                register(w!("Clipboard Viewer Ignore"))?,
                register(w!("KeePassExcludeFromClipboardHistory"))?,
                register(w!("KeePassXC.Password"))?,
                register(w!("org.nspasteboard.ConcealedType"))?,
                register(w!("org.nspasteboard.TransientType"))?,
                register(w!("1Password"))?,
            ],
            drop_effect: register(w!("Preferred DropEffect"))?,
            virtual_files: [
                register(w!("FileGroupDescriptorW"))?,
                register(w!("FileGroupDescriptor"))?,
                register(w!("FileContents"))?,
            ],
        })
    }
}
fn formats() -> Option<Formats> {
    static FORMATS: std::sync::OnceLock<Option<Formats>> = std::sync::OnceLock::new();
    *FORMATS.get_or_init(Formats::new)
}
struct Clipboard;
impl Clipboard {
    fn open(handle: usize, expect: u32) -> Option<Self> {
        if handle == 0 || expect == 0 {
            return None;
        }
        for delay in [0, 4, 8, 16, 24] {
            if delay > 0 {
                thread::sleep(Duration::from_millis(delay))
            }
            if version() != expect || !allowed() {
                return None;
            }
            if unsafe { OpenClipboard(handle as HWND) } != 0 {
                let guard = Self;
                return (version() == expect).then_some(guard);
            }
        }
        None
    }
    fn has(&self, id: u32) -> bool {
        unsafe { IsClipboardFormatAvailable(id) != 0 }
    }
    fn may_share(&self, f: Formats) -> bool {
        self.allowed_format(f, false)
    }
    fn flag(&self, id: u32) -> Option<u32> {
        // SAFETY: 只检查已打开剪贴板中 DWORD 共享策略，不解析其他自定义标记。
        unsafe {
            let data = GetClipboardData(id);
            if data.is_null() || GlobalSize(data) < 4 {
                return None;
            }
            let ptr = GlobalLock(data);
            if ptr.is_null() {
                return None;
            }
            let value = ptr.cast::<u32>().read_unaligned();
            GlobalUnlock(data);
            Some(value)
        }
    }
    fn allowed_format(&self, f: Formats, picture: bool) -> bool {
        policy_for(picture, f, |id| self.has(id), |id| self.flag(id))
    }
}
#[cfg(test)]
fn policy(f: Formats, has: impl Fn(u32) -> bool, flag: impl Fn(u32) -> Option<u32>) -> bool {
    policy_for(false, f, has, flag)
}
// NekoDrop 的「最近收到 → 复制」会同时提供文件列表和解码后的位图。
// 只取系统可转换的 DIB。带拖放动作、虚拟文件、文字或富文本的条目不走此通道。
fn bitmap_drop(f: Formats, has: impl Fn(u32) -> bool) -> bool {
    has(DROP)
        && has(BITMAP)
        && (has(DIBV5) || has(DIB))
        && ![f.drop_effect, TEXT, f.html, f.rtf]
            .into_iter()
            .chain(f.virtual_files)
            .chain(f.original)
            .any(has)
}
fn policy_for(
    picture: bool,
    f: Formats,
    has: impl Fn(u32) -> bool,
    flag: impl Fn(u32) -> Option<u32>,
) -> bool {
    // Codex 和浏览器的“复制图片”会附带 HTML 与源 URL，无 Unicode 文字。
    // 只交付重建的像素，不取 HTML 或链接。带文字或 RTF 的办公选区仍按富文本处理。
    let image = f.pictures().into_iter().any(&has);
    let plain = has(TEXT);
    let rtf = has(f.rtf);
    let pixels_only = image && !plain && !rtf;
    let class = if picture {
        pixels_only
    } else {
        !pixels_only
            && (has(f.html)
                || rtf
                || (plain
                    && (!image
                        || f.original.iter().any(|&id| has(id))
                        || has(f.png)
                        || has(f.mime_png)
                        || f.jpeg.iter().any(|&id| has(id)))))
    };
    class
        && (!has(DROP) || (picture && bitmap_drop(f, &has)))
        && ![f.private, f.origin]
            .into_iter()
            .chain(f.ignore)
            .chain(f.virtual_files)
            .any(&has)
        && [f.history, f.cloud]
            .into_iter()
            .all(|id| !has(id) || flag(id) == Some(1))
}
impl Drop for Clipboard {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}
pub fn candidate(handle: usize, expect: u32) -> bool {
    let Some(f) = formats() else { return false };
    let Some(c) = Clipboard::open(handle, expect) else {
        return false;
    };
    c.may_share(f) && version() == expect && allowed()
}
// 先精确计数再一次性分配。不能把未终止或孤立代理项的内容当作有效文本。
fn decode_local(units: &[u16]) -> Option<Zeroizing<String>> {
    let len = units.iter().position(|&u| u == 0)?;
    if len == 0 || len > LIMIT {
        return None;
    }
    let chars = || char::decode_utf16(units[..len].iter().copied());
    let n = chars().try_fold(0usize, |n, c| n.checked_add(c.ok()?.len_utf8()))?;
    if n > LIMIT || !crate::resource::available(n) {
        return None;
    }
    let mut out = Zeroizing::new(String::new());
    out.try_reserve_exact(n).ok()?;
    for c in chars() {
        out.push(c.ok()?);
    }
    Some(out)
}

// 借用只在 GlobalLock 和剪贴板锁同时有效期间成立。不得在持锁时等待网络。
pub fn with_units<T>(
    handle: usize,
    expected: u32,
    use_it: impl FnOnce(&[u16]) -> Option<T>,
) -> Option<T> {
    let f = formats()?;
    let clip = Clipboard::open(handle, expected)?;
    if !clip.may_share(f) || !clip.has(TEXT) {
        return None;
    }
    // SAFETY: HGLOBAL 大小按 UTF-16 对齐。回调无法返回借用，异常路径也释放锁。
    let value = unsafe {
        let mem = GetClipboardData(TEXT);
        if mem.is_null() {
            return None;
        }
        let count = (GlobalSize(mem) / 2).min(LIMIT + 1);
        if count < 2 {
            return None;
        }
        let data = GlobalLock(mem).cast::<u16>();
        if data.is_null() {
            return None;
        }
        struct Unlock(HGLOBAL);
        impl Drop for Unlock {
            fn drop(&mut self) {
                unsafe {
                    GlobalUnlock(self.0);
                }
            }
        }
        let _unlock = Unlock(mem);
        use_it(std::slice::from_raw_parts(data, count))?
    };
    (version() == expected && allowed() && clip.may_share(f)).then_some(value)
}
pub fn capture_text(handle: usize, expected: u32) -> Option<Zeroizing<String>> {
    with_units(handle, expected, decode_local)
}
pub fn text_types(handle: usize, expected: u32) -> Option<(bool, bool, bool)> {
    let f = formats()?;
    let clip = Clipboard::open(handle, expected)?;
    (clip.may_share(f) && allowed() && version() == expected).then(|| {
        let paired =
            clip.has(TEXT) && !clip.has(f.rtf) && f.pictures().iter().any(|&id| clip.has(id));
        (clip.has(TEXT), clip.has(f.html) || paired, clip.has(f.rtf))
    })
}
pub fn style(handle: usize, expected: u32, html: bool) -> Option<crate::pixels::Bytes> {
    let f = formats()?;
    let clip = Clipboard::open(handle, expected)?;
    let id = if html { f.html } else { f.rtf };
    if !clip.may_share(f) || !allowed() {
        return None;
    }
    let paired = html && clip.has(TEXT) && f.pictures().iter().any(|&id| clip.has(id));
    if !clip.has(id) {
        if !paired || clip.has(f.rtf) {
            return None;
        }
        drop(clip);
        let mut body = crate::markup::fallback(&capture_text(handle, expected)?, true)?;
        let (format, raw) = paired_picture(handle, expected)?;
        crate::markup::append_image(&mut body, format, &raw)?;
        return Some(body);
    }
    let body = copy_global(id, LIMIT)?;
    if !clip.may_share(f) || version() != expected || !allowed() {
        return None;
    }
    drop(clip);
    if paired {
        crate::markup::from_windows_paired(&body, || paired_picture(handle, expected))
    } else if html {
        crate::markup::from_windows(&body)
    } else {
        crate::markup::rtf(body)
    }
}

// 经宿主明确授权后仍需在同一版本核对系统文本。NPP 只传前 65536 个 UTF-16 单元。
pub fn capture_rich(handle: usize, seq: u32, approved: Option<&str>) -> Option<crate::rich::Text> {
    let plain = capture_text(handle, seq);
    if let Some(p) = approved
        && plain
            .as_ref()
            .map_or(!p.is_empty(), |txt| !crate::rich::matches_broker(p, txt))
    {
        return None;
    }
    let f = formats()?;
    let clip = Clipboard::open(handle, seq)?;
    if !clip.may_share(f) || clip.has(TEXT) != plain.is_some() {
        return None;
    }
    let read = |id| clip.has(id).then(|| copy_global(id, LIMIT)).flatten();
    let html = read(f.html);
    let rtf = read(f.rtf);
    if !allowed() || version() != seq || !clip.may_share(f) {
        return None;
    }
    drop(clip);
    let html = html.and_then(|v| crate::markup::from_windows(&v));
    let rtf = rtf.and_then(crate::markup::rtf);
    let plain = if let Some(s) = plain {
        s
    } else {
        let mut raw = if let Some(h) = html.as_ref() {
            crate::markup::html(h, true)?
        } else {
            crate::markup::plain_rtf(rtf.as_ref()?.clone())?
        };
        let buf = std::mem::take(&mut *raw);
        let text = Zeroizing::new(String::from_utf8(buf).ok()?);
        if !crate::session::valid(&text, LIMIT) {
            return None;
        }
        text
    };
    let html = html.and_then(crate::markup::for_phone);
    Some(crate::rich::Text { plain, html, rtf })
}

struct Block(HGLOBAL);
impl Block {
    fn new(data: &[u8]) -> Option<Self> {
        Self::fill(data.len(), |b| {
            b.copy_from_slice(data);
            Some(())
        })
    }
    fn fill(len: usize, fill: impl FnOnce(&mut [u8]) -> Option<()>) -> Option<Self> {
        // SAFETY: SetClipboardData 要求使用可移动的全局内存。移交前由本对象负责清零和释放。
        unsafe {
            if !crate::resource::available(len) {
                return None;
            }
            let block = Self(GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, len));
            if block.0.is_null() {
                return None;
            }
            let raw = GlobalLock(block.0);
            if raw.is_null() {
                return None;
            }
            struct Unlock(HGLOBAL);
            impl Drop for Unlock {
                fn drop(&mut self) {
                    unsafe {
                        GlobalUnlock(self.0);
                    }
                }
            }
            let guard = Unlock(block.0);
            fill(std::slice::from_raw_parts_mut(raw.cast::<u8>(), len))?;
            drop(guard);
            Some(block)
        }
    }
    fn publish(mut self, fmt: u32) -> bool {
        if unsafe { SetClipboardData(fmt, self.0) }.is_null() {
            return false;
        }
        self.0 = null_mut();
        true
    }
}
impl Drop for Block {
    fn drop(&mut self) {
        if self.0.is_null() {
            return;
        }
        unsafe {
            let size = GlobalSize(self.0);
            let p = GlobalLock(self.0);
            if !p.is_null() {
                std::slice::from_raw_parts_mut(p.cast::<u8>(), size).zeroize();
                GlobalUnlock(self.0);
            }
            GlobalFree(self.0);
        }
    }
}
fn encode(text: &str) -> Option<Block> {
    if !crate::session::valid(text, LIMIT) {
        return None;
    }
    // 在最终交给 Windows 的缓冲区直接编码，失败路径由 Block::drop 清零。
    let size = (text.encode_utf16().count() + 1) * 2;
    Block::fill(size, |dest| {
        for (pair, unit) in dest
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(text.encode_utf16().chain([0]))
        {
            pair.copy_from_slice(&unit.to_le_bytes())
        }
        Some(())
    })
}
pub fn publish(handle: usize, expect: u32, body: &str) -> Option<u32> {
    publish_block(handle, expect, Content::Text(encode(body)?))
}
pub fn announce_text(handle: usize, expect: u32, offer: crate::rich::Offer) -> Option<u32> {
    publish_block(handle, expect, Content::Formatted(offer))
}
enum Content {
    Formatted(crate::rich::Offer),
    Text(Block),
    Deferred(Offer),
}
fn publish_block(handle: usize, expect: u32, content: Content) -> Option<u32> {
    let f = formats()?;
    // 正文最后交付。所有分配在清空前完成，任一隐私标记写入失败都不发布正文。
    let blocks = [
        (f.private, Block::new(&1u32.to_le_bytes())?),
        (f.history, Block::new(&0u32.to_le_bytes())?),
        (f.cloud, Block::new(&0u32.to_le_bytes())?),
        (f.origin, Block::new(&1u32.to_le_bytes())?),
    ];
    let opened = Clipboard::open(handle, expect)?;
    if !allowed() || version() != expect || unsafe { EmptyClipboard() } == 0 {
        return None;
    }
    for (fmt, block) in blocks {
        if !allowed() || !block.publish(fmt) {
            return None;
        }
    }
    if !allowed() || !owns(handle) {
        return None;
    }
    match content {
        Content::Formatted(offer) => {
            // 偏好样式的应用会优先选择先登记的格式。纯文本使用同代的独立按需请求。
            use crate::rich::Target::*;
            for t in [Html, Rtf, Plain] {
                let Some(choice) = offer.choice(t) else {
                    continue;
                };
                let id = text_id(f, t);
                unsafe {
                    SetClipboardData(id, null_mut());
                }
                if !opened.has(id) || !owns(handle) || !allowed() {
                    crate::demand::cancel(handle);
                    return None;
                }
                crate::demand::text(t).arm(handle, choice);
            }
        }
        Content::Text(block) => {
            if !block.publish(TEXT) {
                return None;
            }
        }
        Content::Deferred(offer) => {
            // NULL 表示延迟渲染。检查格式可用性，不能把空句柄当作失败或成功的证明。
            for id in f.ids(offer.format).iter().copied().chain([DIBV5]) {
                unsafe {
                    SetClipboardData(id, null_mut());
                }
                if !opened.has(id) || !owns(handle) || !allowed() {
                    return None;
                }
            }
            PENDING.arm(handle, offer);
        }
    }
    drop(opened);
    let new = version();
    if new == 0 || !owns(handle) {
        crate::demand::cancel(handle);
        None
    } else {
        Some(new)
    }
}

pub fn has_files(hwnd: usize, expected: u32) -> bool {
    if unsafe { IsClipboardFormatAvailable(DROP) } == 0 {
        return false;
    }
    let Some(f) = formats() else { return false };
    let Some(c) = Clipboard::open(hwnd, expected) else {
        return false;
    };
    file_policy(f, |id| c.has(id), |id| c.flag(id)) && allowed() && version() == expected
}
// 资源管理器的本地 Ctrl+C 会同时公布 CF_HDROP、FileGroupDescriptorW 和 FileContents。
// 附带描述不是虚拟文件的充分条件。只把序号交给助手，助手独立核实来源、复制动作和本地路径。
fn file_policy(f: Formats, has: impl Fn(u32) -> bool, flag: impl Fn(u32) -> Option<u32>) -> bool {
    has(DROP)
        && !bitmap_drop(f, &has)
        && !has(TEXT)
        && ![f.private, f.origin].into_iter().chain(f.ignore).any(&has)
        && [f.history, f.cloud]
            .into_iter()
            .all(|id| !has(id) || flag(id) == Some(1))
}
pub fn has_picture(hwnd: usize, version: u32) -> bool {
    let Some(f) = formats() else { return false };
    if !f
        .pictures()
        .into_iter()
        .any(|fmt| unsafe { IsClipboardFormatAvailable(fmt) != 0 })
    {
        return false;
    }
    Clipboard::open(hwnd, version).is_some_and(|c| c.allowed_format(f, true))
}
fn copy_global(fmt: u32, cap: usize) -> Option<crate::pixels::Bytes> {
    // SAFETY: 调用方持有 Clipboard 锁。只复制长度已核实的全局内存，解码在关锁后执行。
    unsafe {
        let block = GetClipboardData(fmt);
        if block.is_null() {
            return None;
        }
        let n = GlobalSize(block);
        if n == 0 || n > cap {
            return None;
        }
        let p = GlobalLock(block);
        if p.is_null() {
            return None;
        }
        let slice = std::slice::from_raw_parts(p.cast::<u8>(), n);
        let spare = if cap == crate::pixels::MAX_DIB {
            if slice.get(14..16) == Some(&[24u8, 0]) {
                n / 3 + 124
            } else {
                124
            }
        } else {
            0
        };
        let mut data = crate::pixels::Bytes::new(Vec::new());
        let reserve = (n + spare).min(cap);
        if !crate::resource::available(reserve) || data.try_reserve_exact(reserve).is_err() {
            GlobalUnlock(block);
            return None;
        }
        if matches!(fmt, DIBV5 | DIB) && IsClipboardFormatAvailable(DROP) != 0 {
            let Some((head, body)) = crate::pixels::bitmap_parts(slice) else {
                GlobalUnlock(block);
                return None;
            };
            data.extend_from_slice(head);
            data.extend_from_slice(body);
        } else {
            data.extend_from_slice(slice);
        }
        GlobalUnlock(block);
        Some(data)
    }
}
fn decode_picture(f: Formats, id: u32, data: crate::pixels::Bytes) -> Option<crate::pixels::Bytes> {
    use crate::pixels;
    if [8, 17].contains(&id) {
        pixels::normalize_owned(data)
    } else if f.jpeg.contains(&id) {
        // 全局内存分配可能在 JPEG EOI 后包含对齐零。严禁截掉未知的非零尾随内容。
        let end = data.iter().rposition(|&b| b != 0)? + 1;
        pixels::decode(&data[..end], true)
    } else if id == f.png || id == f.mime_png {
        pixels::decode(&data, false)
    } else {
        None
    }
}
fn choose_picture(
    f: Formats,
    mut read: impl FnMut(u32, usize) -> Option<Option<crate::pixels::Bytes>>,
) -> Option<crate::pixels::Bytes> {
    use crate::pixels;
    for id in f.pictures() {
        // 位图句柄不是 HGLOBAL。Windows 可根据 CF_BITMAP 合成 DIB 或 DIBV5。
        if id == 2 {
            continue;
        }
        let cap = if matches!(id, 8 | 17) {
            pixels::MAX_DIB
        } else {
            pixels::MAX_WIRE
        };
        // 外层 None 表示已撤权、锁屏或发生新复制，内层 None 才允许尝试下一种表示。
        if let Some(raw) = read(id, cap)?
            && let Some(dib) = decode_picture(f, id, raw)
        {
            return Some(dib);
        }
    }
    None
}
fn paired_picture(hwnd: usize, expected: u32) -> Option<(Format, crate::pixels::Bytes)> {
    let f = formats()?;
    let read = |id, cap| {
        let clip = Clipboard::open(hwnd, expected)?;
        if !allowed() || !clip.may_share(f) || !clip.has(TEXT) {
            return None;
        }
        let raw = if clip.has(id) {
            copy_global(id, cap)
        } else {
            None
        };
        (clip.may_share(f) && allowed() && version() == expected).then_some(raw)
    };
    for format in [Format::Gif, Format::Heic, Format::Heif] {
        for &id in f.ids(format) {
            if let Some(mut bytes) = read(id, crate::pixels::MAX_WIRE)?
                && let Some(n) = crate::pixels::encoded_length(&bytes, format.codec())
            {
                bytes.truncate(n);
                return Some((format, bytes));
            }
        }
    }
    let dib = choose_picture(f, read)?;
    Some((Format::Png, crate::pixels::encode(dib)?))
}
pub fn picture_type(hwnd: usize, expected: u32) -> Option<Format> {
    let f = formats()?;
    let clip = Clipboard::open(hwnd, expected)?;
    if !clip.allowed_format(f, true) || !allowed() || version() != expected {
        return None;
    }
    Some(
        [Format::Gif, Format::Heic, Format::Heif]
            .into_iter()
            .find(|kind| f.ids(*kind).iter().any(|&id| clip.has(id)))
            .unwrap_or(Format::Png),
    )
}
pub fn capture_original(
    hwnd: usize,
    expected: u32,
    format: Format,
) -> Option<crate::pixels::Bytes> {
    let f = formats()?;
    for &id in f.ids(format) {
        let clip = Clipboard::open(hwnd, expected)?;
        if !clip.allowed_format(f, true) || !allowed() {
            return None;
        }
        if !clip.has(id) {
            continue;
        }
        let Some(mut data) = copy_global(id, crate::pixels::MAX_WIRE) else {
            continue;
        };
        drop(clip);
        if !allowed() || version() != expected {
            return None;
        }
        if let Some(n) = crate::pixels::encoded_length(&data, format.codec()) {
            data.truncate(n);
            return Some(data);
        }
    }
    None
}
pub fn capture_picture(hwnd: usize, expected: u32) -> Option<crate::pixels::Bytes> {
    let f = formats()?;
    let dib = choose_picture(f, |id, cap| {
        let clip = Clipboard::open(hwnd, expected)?;
        if !clip.allowed_format(f, true) {
            return None;
        }
        // 文件与位图共存时忽略所有额外编码，只取系统图像，不访问路径。
        let raw = if (!clip.has(DROP) || matches!(id, DIB | DIBV5)) && clip.has(id) {
            copy_global(id, cap)
        } else {
            None
        };
        drop(clip);
        (version() == expected && allowed()).then_some(raw)
    })?;
    if version() != expected || !allowed() {
        return None;
    }
    crate::pixels::encode(dib)
}
// 直接解码到待交给系统的可移动内存，复核版本或授权不通过时由 Block 清零释放。
pub struct Picture(Block);
#[cfg(test)]
impl Picture {
    pub fn test_bytes(self) -> Option<crate::pixels::Bytes> {
        // 只有测试构建会回读本进程刚分配的 HGLOBAL，未交给 Windows 剪贴板。
        let mem = self.0.0;
        unsafe {
            let n = GlobalSize(mem);
            if !(124..=crate::pixels::MAX_DIB + 32).contains(&n) {
                return None;
            }
            let p = GlobalLock(mem).cast::<u8>();
            if p.is_null() {
                return None;
            }
            let bytes = std::slice::from_raw_parts(p, n);
            let len = 124 + u32::from_le_bytes(bytes[20..24].try_into().unwrap()) as usize;
            let result = bytes
                .get(..len)
                .map(|d| crate::pixels::Bytes::new(d.to_vec()));
            GlobalUnlock(mem);
            result
        }
    }
}
pub fn prepare_picture(raw: &[u8], jpeg: bool) -> Option<Picture> {
    let decoder = crate::pixels::Decoder::new(raw, jpeg)?;
    Block::fill(decoder.len, |dst| decoder.render(dst)).map(Picture)
}
// 对应 helper/kinds.inc 的文件编号。只处理已经由本次文件通道校验过的图片。
fn photo_block(kind: u32, bytes: &[u8], fmt: u32) -> Option<Block> {
    let format = match kind {
        7 => Format::Png,
        8 => Format::Jpeg,
        9 => Format::Gif,
        10 => Format::Heic,
        18 => Format::Heif,
        _ => return None,
    };
    if !matches!(fmt, DIBV5 | DIB) {
        if !format.native() || !formats()?.ids(format).contains(&fmt) {
            return None;
        }
        let n = crate::pixels::encoded_length(bytes, format.codec())?;
        return Block::new(&bytes[..n]);
    }
    let d = crate::pixels::Decoder::with_codec(bytes, format.codec())?;
    if fmt == DIB {
        Block::fill(d.dib_len(), |dst| d.render_dib(dst))
    } else {
        Block::fill(d.len, |dst| d.render(dst))
    }
}

// SAFETY: 由本进程 OLE 提供者同步调用。映射在返回前有效，成功时将 HGLOBAL 所有权移交给调用方。
#[unsafe(no_mangle)]
unsafe extern "C" fn nc_photo_block(kind: u32, data: *const u8, len: u32, fmt: u32) -> HGLOBAL {
    if data.is_null() || len == 0 || len as usize > crate::pixels::MAX_WIRE {
        return null_mut();
    }
    std::panic::catch_unwind(|| {
        let bytes = unsafe { std::slice::from_raw_parts(data, len as usize) };
        let mut block = photo_block(kind, bytes, fmt)?;
        Some(std::mem::replace(&mut block.0, null_mut()))
    })
    .ok()
    .flatten()
    .unwrap_or(null_mut())
}

pub fn announce_picture(hwnd: usize, expected: u32, offer: Offer) -> Option<u32> {
    publish_block(hwnd, expected, Content::Deferred(offer))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_photo_supplies_both_dib_headers_and_rejects_wrong_types() {
        let mut dib = vec![0u8; 40 + 8];
        dib[0..4].copy_from_slice(&40u32.to_le_bytes());
        dib[4..8].copy_from_slice(&2u32.to_le_bytes());
        dib[8..12].copy_from_slice(&1i32.to_le_bytes());
        dib[12..16].copy_from_slice(&0x200001u32.to_le_bytes());
        dib[40..].copy_from_slice(&[4, 30, 78, 255, 6, 56, 9, 255]);
        let full = crate::pixels::normalize_owned(crate::pixels::Bytes::new(dib)).unwrap();
        let png = crate::pixels::encode(full.clone()).unwrap();
        let v5 = Picture(photo_block(7, &png, DIBV5).unwrap())
            .test_bytes()
            .unwrap();
        assert_eq!(v5.as_slice(), full.as_slice());
        let legacy = TextBlock(photo_block(7, &png, DIB).unwrap(), DIB)
            .sample()
            .unwrap();
        assert_eq!(&legacy[0..4], &40u32.to_le_bytes());
        assert_eq!(&legacy[16..20], &[0; 4]);
        assert_eq!(&legacy[40..48], &full[124..]);
        assert!(photo_block(8, &png, DIB).is_none());
        assert!(photo_block(1, &png, DIBV5).is_none());
        assert!(photo_block(7, &png[..png.len() - 1], DIBV5).is_none());
        assert!(photo_block(7, &png, DROP).is_none());
        assert!(unsafe { nc_photo_block(7, null(), 10, DIB) }.is_null());
    }

    #[test]
    fn reject_private_origin_file_and_malformed_permissions() {
        let f = Formats {
            origin: 40,
            private: 41,
            history: 42,
            cloud: 43,
            png: 44,
            mime_png: 47,
            jpeg: [48, 49, 59],
            original: [61, 62, 63, 64, 65, 66],
            html: 45,
            rtf: 46,
            ignore: [50, 51, 52, 53, 54, 55],
            virtual_files: [56, 57, 58],
            drop_effect: 60,
        };
        for dib in [DIBV5, DIB] {
            let recent = |id| [DROP, BITMAP, dib].contains(&id);
            assert!(policy_for(true, f, recent, |_| None));
            assert!(!policy_for(false, f, recent, |_| None));
            assert!(!file_policy(f, recent, |_| None));
            for block in [f.private, f.origin, f.history, f.cloud, TEXT, f.rtf, f.html]
                .into_iter()
                .chain(f.ignore)
                .chain(f.virtual_files)
                .chain(f.original)
            {
                assert!(!policy_for(
                    true,
                    f,
                    |id| recent(id) || id == block,
                    |_| Some(0)
                ));
            }
            let explorer_preview = |id| recent(id) || id == f.drop_effect;
            assert!(file_policy(f, explorer_preview, |_| None));
            assert!(!policy_for(true, f, explorer_preview, |_| None));
        }
        let explorer = |id| [15, f.virtual_files[0], f.virtual_files[2]].contains(&id);
        assert!(file_policy(f, explorer, |_| None));
        assert!(file_policy(f, |id| id == 15, |_| None));
        assert!(!file_policy(
            f,
            |id| f.virtual_files.contains(&id),
            |_| None
        ));
        assert!(!policy_for(
            true,
            f,
            |id| explorer(id) || id == f.png,
            |_| None
        ));
        assert!(!policy_for(
            false,
            f,
            |id| explorer(id) || id == TEXT,
            |_| None
        ));
        for forbidden in [TEXT, f.private, f.origin, f.cloud, f.history]
            .into_iter()
            .chain(f.ignore)
        {
            assert!(!file_policy(
                f,
                |id| explorer(id) || id == forbidden,
                |_| Some(0)
            ));
        }
        for rich in [f.html, f.rtf] {
            let example = |id| [rich, TEXT, 8, 2].contains(&id);
            assert!(policy_for(false, f, example, |_| None));
            assert!(!policy_for(true, f, example, |_| None));
            assert!(!policy_for(
                false,
                f,
                |id| example(id) || id == f.private,
                |_| None
            ));
            assert!(policy_for(false, f, |id| id == rich, |_| None));
        }
        // 真机故障对应的组合同步。URL 不是像素来源；无文字时 HTML 仅是伴随描述。
        let codex = |id| [f.html, f.png, 2, 8, 17, 73].contains(&id);
        assert!(policy_for(true, f, codex, |_| None));
        assert!(!policy_for(false, f, codex, |_| None));
        assert!(!policy_for(true, f, |id| codex(id) || id == TEXT, |_| None));
        for deny in [15, f.origin, f.private, f.history, f.cloud, f.rtf]
            .into_iter()
            .chain(f.ignore)
            .chain(f.virtual_files)
        {
            assert!(!policy_for(
                true,
                f,
                |id| codex(id) || id == deny,
                |_| Some(0)
            ));
        }
        // 复制时首选 PNG 损坏，DIBV5 仍然完整。撤权时不可再探测次选格式。
        let dib = || {
            let mut b = crate::pixels::Bytes::new(vec![0; 44]);
            b[0] = 40;
            b[4] = 1;
            b[8] = 1;
            b[12] = 1;
            b[14] = 32;
            b[40..44].copy_from_slice(&[5, 6, 7, 0]);
            b
        };
        let img = choose_picture(f, |id, _| {
            Some(if id == f.png {
                Some(crate::pixels::Bytes::new(vec![7; 20]))
            } else if id == 17 {
                Some(dib())
            } else {
                None
            })
        })
        .unwrap();
        assert_eq!(&img[124..], &[5, 6, 7, 255]);
        let png = crate::pixels::encode(img.clone()).unwrap();
        assert_eq!(decode_picture(f, f.mime_png, png).unwrap(), img);
        assert!(
            choose_picture(f, |id, _| {
                assert_eq!(id, f.png);
                None
            })
            .is_none()
        );
        for typ in [f.png, f.jpeg[0], f.original[0], f.original[2]] {
            assert!(policy_for(
                false,
                f,
                |id| [typ, TEXT].contains(&id),
                |_| None
            ));
            assert!(!policy_for(
                false,
                f,
                |id| [typ, TEXT, f.private].contains(&id),
                |_| None
            ));
        }
        for typ in f.pictures() {
            assert!(policy_for(true, f, |id| id == typ, |_| None));
            assert!(!policy_for(false, f, |id| id == typ, |_| None));
            for tag in [TEXT, 15, f.private, f.origin, f.history, f.cloud]
                .into_iter()
                .chain(f.ignore)
                .chain(f.virtual_files)
            {
                assert!(!policy_for(
                    true,
                    f,
                    |id| id == typ || id == tag,
                    |_| Some(0)
                ))
            }
        }
        assert!(policy(f, |id| id == TEXT, |_| panic!("不应请求策略值")));
        assert!(!policy(f, |_| false, |_| None));
        for flag in [f.private, f.origin, 15, 2, 8, 17]
            .into_iter()
            .chain(f.ignore)
            .chain(f.virtual_files)
        {
            assert!(!policy(f, |id| id == flag || id == TEXT, |_| Some(1)))
        }
        for flag in [f.history, f.cloud] {
            for bit in [None, Some(0), Some(1), Some(2)] {
                assert_eq!(
                    policy(f, |id| id == flag || id == TEXT, |_| bit),
                    bit == Some(1)
                );
            }
        }
    }
    #[test]
    fn local_text_exact_utf16_and_budget() {
        for text in [
            "  中文\r\n\t👩‍💻  ",
            "   ",
            &"a".repeat(131_073),
            &"语".repeat(90_001),
        ] {
            let units: Vec<_> = text.encode_utf16().chain([0, 23]).collect();
            assert_eq!(decode_local(&units).unwrap().as_str(), text);
        }
        for invalid in [
            vec![],
            vec![0],
            vec![65],
            vec![0xd800, 0],
            vec![0xdc00, 0],
            vec![65; 131_073],
        ] {
            assert!(decode_local(&invalid).is_none());
        }
    }
    #[test]
    fn exact_encoding_and_bounds() {
        let s = "\t 中文🍎\r\n  ";
        let mem = encode(s).unwrap();
        let mut encoded = vec![0u8; (s.encode_utf16().count() + 1) * 2];
        unsafe {
            let raw = GlobalLock(mem.0).cast::<u8>();
            assert!(!raw.is_null() && GlobalSize(mem.0) >= encoded.len());
            std::ptr::copy_nonoverlapping(raw, encoded.as_mut_ptr(), encoded.len());
            GlobalUnlock(mem.0);
        }
        assert_eq!(&encoded[encoded.len() - 2..], &[0, 0]);
        let units: Vec<_> = encoded
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .collect();
        assert_eq!(String::from_utf16(&units[..units.len() - 1]).unwrap(), s);
        assert!(encode(&"A".repeat(262_145)).is_some());
        assert!(encode(&"中".repeat(100_000)).is_some());
        assert!(encode("a\0b").is_none());
        assert!(encode("").is_none());
    }
}
