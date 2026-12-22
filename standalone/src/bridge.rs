// SPDX-License-Identifier: GPL-2.0-only
//! 双向引擎共用的隐私和版本保护。正文只存在于本次请求和设备传输中。
#[cfg(test)]
use crate::station::{self as win, interactive};
use crate::{LIMIT, gate, ipc, session::*};
#[cfg(not(test))]
use crate::{interactive, win};
use std::{
    cell::RefCell,
    panic::{AssertUnwindSafe, catch_unwind},
    time::Instant,
};
#[derive(Default)]
struct Versions {
    baseline: u32,
    receiving: Option<u32>,
    sending: Option<u32>,
}
impl Versions {
    fn reset(&mut self, n: u32) {
        *self = Self {
            baseline: n,
            ..Default::default()
        }
    }
    fn before(&mut self, n: u32) {
        self.receiving = (n != 0 && n == self.baseline).then_some(n)
    }
    fn take(&mut self, n: u32) -> bool {
        self.sending = None;
        self.receiving = None;
        if n == 0 || n == self.baseline {
            return false;
        }
        self.baseline = n;
        self.sending = Some(n);
        true
    }
    fn accept(&mut self, n: u32) -> bool {
        self.receiving.take() == Some(n) && n != 0 && n == self.baseline
    }
}
#[derive(Default)]
struct Bridge {
    handle: usize,
    versions: Versions,
    last: Option<Instant>,
    connected_at: Option<Instant>,
    error: Option<&'static str>,
}
thread_local! {static PC:RefCell<Bridge>=RefCell::new(Bridge::default());}
pub fn attach(hwnd: usize) {
    PC.with_borrow_mut(|b| {
        b.handle = hwnd;
        b.versions = Versions::default();
        b.connected_at = None;
        b.error = None;
    })
}
pub fn online_for() -> Option<std::time::Duration> {
    PC.with_borrow(|b| b.connected_at.map(|at| at.elapsed()))
}
pub fn fault() -> Option<&'static str> {
    PC.with_borrow(|b| b.error)
}
fn permitted() -> bool {
    ipc::authorized() && interactive().is_ok()
}
impl Bridge {
    fn denied(&mut self, reason: &'static str) -> i32 {
        crate::demand::cancel(self.handle);
        self.error = Some(reason);
        gate::cancel_active();
        0
    }
    fn take_text(&mut self) -> Option<crate::outgoing::Copy> {
        let seq = win::version();
        if !permitted() || !self.versions.take(seq) {
            return None;
        }
        let h = self.handle;
        let granted = if ipc::local().is_some() {
            None
        } else {
            match ipc::read(&mut self.last, || win::candidate(h, seq)) {
                ipc::Access::Text(text) => Some(text),
                ipc::Access::Skip => return None,
                ipc::Access::Refused => {
                    self.denied("读取授权不可用，请检查插件的读取剪贴板权限");
                    return None;
                }
            }
        };
        if !permitted() || seq != win::version() {
            return None;
        }
        crate::outgoing::select(h, seq, granted.as_deref().map(String::as_str))
    }
    fn receive(&mut self, buf: *mut u8, n: u32) -> i32 {
        if buf.is_null() || n == 0 || n as usize > LIMIT {
            return 0;
        }
        let expect = win::version();
        if !self.versions.accept(expect) {
            return 1;
        }
        // SAFETY: 仅由引擎在借用的 UTF-8 字符串存活期间调用，不向任何异步任务传递指针。
        let raw = unsafe { std::slice::from_raw_parts(buf, n as usize) };
        let Ok(body) = std::str::from_utf8(raw) else {
            return 0;
        };
        if !valid(body, LIMIT) {
            return 0;
        }
        if !ipc::write_allowed() {
            return self.denied("写入授权不可用，请检查插件的写入剪贴板权限");
        }
        if !permitted() {
            return 0;
        }
        if let Some(next) = win::publish(self.handle, expect, body) {
            self.versions.reset(next);
            ipc::item_ok();
        } else if win::version() == expect {
            ipc::item_status("系统剪贴板忙，已跳过这一次。请重新复制", "warn", "retry");
        }
        1
    }
    fn handle(&mut self, event: u32, buf: *mut u8, n: u32) -> i32 {
        if !permitted() {
            return 0;
        }
        match event {
            CHECK => 1,
            READY => {
                self.connected_at.get_or_insert_with(Instant::now);
                crate::demand::cancel(self.handle);
                self.versions.reset(win::version());
                ipc::connected();
                1
            }
            LOCK => {
                crate::demand::cancel(self.handle);
                self.versions.reset(0);
                ipc::phone_locked();
                1
            }
            BEFORE_READ => {
                // 延迟交付后系统可能再次增加序号。只吸收仍属自己的序号，避免吞掉新复制。
                let n = win::version();
                if win::owns(self.handle) && n != self.versions.baseline {
                    self.versions.reset(n);
                }
                self.versions.before(n);
                1
            }
            RECEIVE => self.receive(buf, n),
            CONFIRM => i32::from(
                self.versions
                    .sending
                    .take()
                    .is_some_and(|v| win::candidate(self.handle, v)),
            ),
            SKIP => {
                crate::demand::cancel(self.handle);
                self.versions.reset(win::version());
                1
            }
            WRITTEN => {
                ipc::item_ok();
                1
            }
            _ => 0,
        }
    }
}

pub fn take_text() -> Option<crate::outgoing::Copy> {
    PC.with_borrow_mut(Bridge::take_text)
}
pub enum PictureEvent {
    TryText,
    Skip,
    Send { version: u32 },
}
pub fn take_picture() -> PictureEvent {
    PC.with_borrow_mut(|b| {
        if !permitted() {
            return PictureEvent::Skip;
        }
        let seq = win::version();
        if seq == b.versions.baseline || seq == 0 {
            return PictureEvent::Skip;
        }
        // 按需提交位图也可能改变序号。自己的更新不占用每秒一次的宿主读取额度。
        if win::owns(b.handle) {
            b.versions.reset(seq);
            return PictureEvent::Skip;
        }
        let handle = b.handle;
        if !win::has_picture(handle, seq) {
            return PictureEvent::TryText;
        }
        if !b.versions.take(seq) {
            return PictureEvent::Skip;
        }
        // 必须由宿主接受本次读取授权。对图片而言，宿主不应返回任何文字。
        let still_picture = || permitted() && win::has_picture(handle, seq);
        if ipc::local().is_none() {
            match ipc::read(&mut b.last, still_picture) {
                ipc::Access::Text(reply) if reply.is_empty() && still_picture() => (),
                ipc::Access::Refused => {
                    b.denied("读取授权不可用，请检查读取剪贴板权限");
                    return PictureEvent::Skip;
                }
                _ => return PictureEvent::Skip,
            }
        } else if !still_picture() {
            return PictureEvent::Skip;
        }
        PictureEvent::Send { version: seq }
    })
}
pub fn picture_format(version: u32) -> Option<crate::media::Format> {
    PC.with_borrow(|b| {
        if b.versions.baseline != version || !permitted() {
            return None;
        }
        win::picture_type(b.handle, version)
    })
}
pub fn picture_bytes(version: u32, format: crate::media::Format) -> Option<crate::pixels::Bytes> {
    PC.with_borrow(|b| {
        if b.versions.baseline != version || !permitted() || !win::has_picture(b.handle, version) {
            return None;
        }
        let png = if format.native() {
            win::capture_original(b.handle, version, format)?
        } else {
            win::capture_picture(b.handle, version)?
        };
        (permitted() && win::has_picture(b.handle, version)).then_some(png)
    })
}
pub fn confirm_picture(seq: u32) -> bool {
    PC.with_borrow_mut(|b| {
        permitted() && b.versions.sending.take() == Some(seq) && win::has_picture(b.handle, seq)
    })
}
/// 在收到 Windows 事件的同一轮，手机也有新内容时才调用。
/// 已经处理的序号、仍由本窗口持有的延迟提供不会成为本地新复制。
/// 检查期间有另一次变化、未知序号或未建立基线时，保留本机剪贴板。
pub fn new_local_copy() -> bool {
    PC.with_borrow(|b| {
        let n = win::version();
        if n == 0 || b.handle == 0 || b.versions.baseline == 0 {
            return true;
        }
        let changed = n != b.versions.baseline && !win::owns(b.handle);
        changed || n != win::version()
    })
}
pub fn local_unchanged() -> bool {
    PC.with_borrow(|b| {
        permitted() && b.versions.baseline != 0 && b.versions.baseline == win::version()
    })
}
pub fn can_render() -> bool {
    PC.with_borrow(|b| permitted() && win::owns(b.handle))
}
pub fn authorize_render() -> bool {
    if !can_render() {
        return false;
    }
    if !ipc::write_allowed() {
        PC.with_borrow_mut(|b| b.denied("剪贴板写入未获授权，请检查剪贴板权限"));
        return false;
    }
    can_render()
}
pub fn document_allowed() -> bool {
    permitted() && gate::plan().files
}
pub fn files_unchanged() -> bool {
    document_allowed() && local_unchanged()
}
pub fn take_files() -> Option<u32> {
    PC.with_borrow_mut(|b| {
        if !document_allowed() {
            return None;
        }
        let id = win::version();
        let hwnd = b.handle;
        if id == 0
            || id == b.versions.baseline
            || win::owns(hwnd)
            || !win::has_files(hwnd, id)
            || !b.versions.take(id)
        {
            return None;
        }
        let valid = || document_allowed() && win::has_files(hwnd, id);
        if ipc::local().is_none() {
            match ipc::read(&mut b.last, valid) {
                ipc::Access::Text(s) if s.is_empty() => (),
                ipc::Access::Refused => {
                    b.denied("文件读取未获授权，请检查剪贴板权限");
                    return None;
                }
                _ => return None,
            }
        }
        valid().then_some(id)
    })
}
pub fn prepare_document() -> Option<u32> {
    PC.with_borrow_mut(|b| {
        let seq = win::version();
        if !document_allowed() || !b.versions.accept(seq) {
            return None;
        }
        if !ipc::write_allowed() {
            b.denied("文件写入未获授权，请检查剪贴板权限");
            return None;
        }
        (seq == win::version() && document_allowed()).then_some(seq)
    })
}
pub fn retry_picture(seq: u32) -> bool {
    PC.with_borrow_mut(|b| {
        if seq == 0 || seq != b.versions.baseline || !document_allowed() || win::version() != seq {
            return false;
        }
        b.versions.before(seq);
        true
    })
}
pub fn authorize_document() -> bool {
    if !document_allowed() {
        return false;
    }
    if !ipc::write_allowed() {
        PC.with_borrow_mut(|b| b.denied("文件写入未获授权，请检查剪贴板权限"));
        return false;
    }
    document_allowed()
}
pub fn own_document(ticket: &crate::file_link::Ticket) -> bool {
    // Explorer 获取 OLE 内容时可能增加序号。只要所有权仍在本助手就不能撤销。
    if !ticket.live() {
        return false;
    }
    let n = win::version();
    if !ticket.live() {
        return false;
    }
    if n != 0 && n == win::version() {
        PC.with_borrow_mut(|b| b.versions.reset(n));
    }
    true
}
pub fn cleared_document(seq: u32) {
    if seq != 0 && win::version() == seq {
        PC.with_borrow_mut(|b| b.versions.reset(seq))
    }
}
pub fn announce_text(offer: crate::rich::Offer) -> crate::Result<()> {
    PC.with_borrow_mut(|b| {
        let expect = win::version();
        if !permitted() || !b.versions.accept(expect) {
            return Ok(());
        }
        if !ipc::write_allowed() {
            b.denied("写入授权不可用，请检查插件的写入剪贴板权限");
            return Err(crate::Fault::Denied);
        }
        if permitted()
            && let Some(seq) = win::announce_text(b.handle, expect, offer)
        {
            b.versions.reset(seq);
            let label = if offer.choice(crate::rich::Target::Html).is_some() {
                "已登记富文本 · 可在支持格式的应用中粘贴"
            } else {
                "已登记文字 · 保持连接即可重复粘贴"
            };
            ipc::status(label, "ok", "pause");
        } else if permitted() && win::version() == expect {
            ipc::item_status("无法登记文字 · 请重新复制", "warn", "pause");
        }
        Ok(())
    })
}
pub fn announce_picture(offer: crate::media::Offer) -> crate::Result<()> {
    PC.with_borrow_mut(|b| {
        let expect = win::version();
        if !permitted() || !b.versions.accept(expect) {
            return Ok(());
        }
        if !ipc::write_allowed() {
            b.denied("图片写入未获授权，请检查剪贴板权限");
            return Err(crate::Fault::Denied);
        }
        if permitted()
            && let Some(next) = win::announce_picture(b.handle, expect, offer)
        {
            b.versions.reset(next);
            ipc::item_ok();
        }
        Ok(())
    })
}
pub extern "C" fn host(event: u32, buf: *mut u8, n: u32) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        PC.with_borrow_mut(|b| b.handle(event, buf, n))
    }))
    .unwrap_or(0)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn never_push_history_or_own_output() {
        let mut v = Versions::default();
        v.reset(300);
        assert!(!v.take(300));
        v.before(300);
        assert!(v.accept(300));
        v.reset(305);
        assert!(!v.take(305));
        assert!(!v.take(305));
        assert!(v.take(306));
        assert!(!v.take(306));
        v.reset(310);
        assert!(!v.take(310));
    }
    #[test]
    fn local_change_wins_and_unknown_fails_closed() {
        let mut v = Versions::default();
        v.reset(1);
        v.before(2);
        assert!(!v.accept(2));
        v.before(1);
        assert!(!v.accept(2));
        v.before(1);
        assert!(v.take(2));
        assert!(!v.accept(1));
        v.before(0);
        assert!(!v.accept(0));
        assert!(!v.take(0));
    }
}
