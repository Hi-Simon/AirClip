// SPDX-License-Identifier: GPL-2.0-only
//! 从本项目 transport/src/session.rs 0.4 分出，沿用原有调度及共享回归测试。
//! 二进制只在本次调用内借用，不进入文本 ABI 或 JSON Lines。
use crate::{Fault, Result};
use crate::{
    bridge,
    demand::{Job, PENDING},
    document::Pdf,
    file_link::Ticket,
    media::Offer,
    pixels::Bytes,
};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;
use tokio::sync::Notify;
#[cfg(test)]
use tokio::time::timeout;
use zeroize::{Zeroize, Zeroizing};
#[path = "../../src/timing.rs"]
mod timing;

pub type Host = extern "C" fn(u32, *mut u8, u32) -> i32;
pub(crate) const CHECK: u32 = 1;
pub(crate) const READY: u32 = 2;
pub(crate) const RECEIVE: u32 = 3;
pub(crate) const SKIP: u32 = 4;
pub(crate) const TAKE: u32 = 5;
pub(crate) const LOCK: u32 = 6;
pub(crate) const WRITTEN: u32 = 7;
pub(crate) const CONFIRM: u32 = 8;
pub(crate) const BEFORE_READ: u32 = 9;
const REFRESH: u32 = 1;
const SEND: u32 = 2;
const STOP: u32 = 4;

#[derive(Default)]
pub struct Signals {
    flags: AtomicU32,
    stopping: AtomicBool,
    wake: Notify,
    stop: Notify,
}
impl Signals {
    pub(crate) fn request(&self, flags: u32) {
        if flags & STOP != 0 {
            // 回调可以在同一轮 poll 内发出停止。Notify 只负责唤醒，不能作为持久状态。
            self.stopping.store(true, Ordering::Release);
            self.stop.notify_one();
            self.wake.notify_one();
            return;
        }
        if !self.stopping() && flags & (REFRESH | SEND) != 0 {
            self.flags
                .fetch_or(flags & (REFRESH | SEND), Ordering::Release);
            self.wake.notify_one();
        }
    }
    fn stopping(&self) -> bool {
        self.stopping.load(Ordering::Acquire)
    }
    pub(crate) async fn cancelled(&self) {
        if !self.stopping() {
            self.stop.notified().await;
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Config {
    pub factor: u64,
    pub send: bool,
    pub receive: bool,
    pub limit: usize,
}
pub(crate) struct Snapshot {
    pub revision: i64,
    pub candidate: bool,
    pub text: Option<Zeroizing<String>>,
}

pub(crate) trait Phone {
    async fn unlocked(&mut self) -> Result<bool>;
    // None 要求只取变更编号，禁止解析历史正文。
    async fn read(&mut self, limit: Option<usize>) -> Result<Snapshot>;
    async fn write(&mut self, text: &str) -> Result<()>;
    async fn write_formatted(&mut self, data: &crate::rich::Text) -> Result<bool> {
        self.write(&data.plain).await.map(|_| true)
    }
    async fn write_requested(&mut self, _: crate::outgoing::Selection) -> bool {
        false
    }
    async fn changed(&mut self);
    fn supports_images(&self) -> bool {
        false
    }
    fn skipped_note(&self) -> Option<&crate::rich::Skipped> {
        None
    }
    fn text_offer(&self) -> Option<crate::rich::Offer> {
        None
    }
    async fn fetch_text(
        &mut self,
        _choice: crate::rich::Choice,
        _live: impl Fn() -> bool,
    ) -> Option<Bytes> {
        None
    }
    fn offer(&self) -> Option<Offer> {
        None
    }
    fn pdf(&self) -> Option<Pdf> {
        None
    }
    fn files(&self) -> Option<crate::document::Batch> {
        self.pdf().map(Into::into)
    }
    async fn fetch_file(
        &mut self,
        index: usize,
        doc: &crate::document::Batch,
        t: &mut Ticket,
    ) -> Option<()> {
        use crate::body::Sink;
        if index != 0 {
            return None;
        }
        let pdf = doc.pdf()?;
        let data = self
            .fetch_pdf(pdf, || t.live() && bridge::document_allowed())
            .await?;
        if !crate::document::valid(pdf, &data) || !t.live() || !bridge::document_allowed() {
            return None;
        }
        t.begin(data.len()).await?;
        t.push(&data).await
    }
    async fn put_files(&mut self, _: &mut crate::file_link::Copied) -> bool {
        false
    }
    async fn fetch_pdf(&mut self, _pdf: Pdf, _live: impl Fn() -> bool) -> Option<Bytes> {
        None
    }
    async fn fetch(&mut self, _offer: Offer) -> Result<Option<Bytes>> {
        Ok(None)
    }
    async fn provide_picture(
        &mut self,
        version: u32,
        format: crate::media::Format,
    ) -> Result<Option<usize>> {
        let Some(png) = bridge::picture_bytes(version, format) else {
            return Ok(None);
        };
        self.put_png(&png).await?;
        Ok(Some(png.len()))
    }
    async fn put_png(&mut self, _png: &[u8]) -> Result<()> {
        Err(Fault::Denied)
    }
}

fn signal(host: Host, event: u32) -> Result<()> {
    if host(event, std::ptr::null_mut(), 0) > 0 {
        Ok(())
    } else {
        Err(Fault::Denied)
    }
}

struct Sync {
    config: Config,
    host: Host,
    revision: Option<i64>,
    ticket: Option<Ticket>,
    scratch: Zeroizing<Vec<u8>>,
}
impl Sync {
    fn new(config: Config, host: Host) -> Self {
        Self {
            config,
            host,
            revision: None,
            ticket: None,
            scratch: Zeroizing::new(Vec::new()),
        }
    }

    async fn available(&mut self, phone: &mut impl Phone) -> Result<bool> {
        signal(self.host, CHECK)?;
        if phone.unlocked().await? {
            return Ok(true);
        }
        self.ticket = None;
        if self.revision.take().is_some() {
            signal(self.host, LOCK)?;
        }
        Ok(false)
    }

    // Windows 实际请求位图之后才走此处。消费进程持有剪贴板，禁止在这里再次打开它。
    async fn render(&mut self, phone: &mut impl Phone, job: Job) -> Result<()> {
        if !job.live(&PENDING)
            || phone.offer() != Some(job.offer)
            || !bridge::authorize_render()
            || !self.available(phone).await?
            || !job.live(&PENDING)
            || !bridge::can_render()
        {
            return Ok(());
        }
        let Some(raw) = phone.fetch(job.offer).await? else {
            return Ok(());
        };
        if !job.live(&PENDING) || !bridge::can_render() || !self.available(phone).await? {
            return Ok(());
        }
        let current = phone.read(None).await?;
        if current.revision != job.offer.revision || phone.offer() != Some(job.offer) {
            PENDING.invalidate(None);
            return Ok(());
        }
        if job.live(&PENDING) && self.available(phone).await? && bridge::can_render() {
            job.answer(&PENDING, raw);
        }
        Ok(())
    }
    async fn render_text(
        &mut self,
        phone: &mut impl Phone,
        job: Job<crate::rich::Choice>,
    ) -> Result<()> {
        let choice = job.offer;
        let slot = crate::demand::text(choice.target);
        let live = || job.live(slot) && bridge::can_render();
        if !live()
            || phone.text_offer() != Some(choice.offer)
            || !bridge::authorize_render()
            || !self.available(phone).await?
        {
            return Ok(());
        }
        let Some(data) = Box::pin(phone.fetch_text(choice, live)).await else {
            return Ok(());
        };
        if !live() || !self.available(phone).await? {
            return Ok(());
        }
        let current = phone.read(None).await?;
        if current.revision != choice.offer.revision || phone.text_offer() != Some(choice.offer) {
            crate::demand::invalidate_text(None);
            return Ok(());
        }
        if self.available(phone).await? && live() {
            job.answer(slot, data);
        }
        Ok(())
    }
    // 只有辅助程序的 IStream 需要正文时才运行，取数前后均核对锁屏和来源代次。
    async fn provide(&mut self, phone: &mut impl Phone, t: &mut Ticket) -> Result<bool> {
        let doc = t.batch.clone();
        if !t.live()
            || self.revision != Some(doc.revision)
            || !bridge::authorize_document()
            || !self.available(phone).await?
            || !t.live()
            || !bridge::document_allowed()
        {
            return Ok(false);
        }
        let Some(index) = t.request_index().await else {
            return Ok(false);
        };
        if phone.read(None).await?.revision != doc.revision
            || phone.files().as_ref() != Some(&doc)
            || !self.available(phone).await?
        {
            return Ok(false);
        }
        if phone.fetch_file(index, &doc, t).await.is_none() {
            return Ok(false);
        }
        if !t.live()
            || !bridge::document_allowed()
            || !self.available(phone).await?
            || phone.read(None).await?.revision != doc.revision
            || phone.files().as_ref() != Some(&doc)
            || !self.available(phone).await?
        {
            return Ok(false);
        }
        Ok(t.commit(bridge::document_allowed).await)
    }
    // 手机可能重封装文件或图片。成功取件后的紧邻版本不得覆盖电脑源剪贴板，尤其是 Ctrl+X。
    // 只推进防回写基线，不能把一次取件等同于目标应用粘贴成功。跳号交给下一轮处理。
    fn absorb_delivery(&mut self, before: i64, after: i64, delivered: bool, reflected: bool) {
        if before.checked_add(1) == Some(after) && (delivered || reflected) {
            self.revision = Some(after);
        }
    }
    // 每次建立连接或解锁后先记住当前代次，两个方向均不补发旧内容。
    async fn step(&mut self, phone: &mut impl Phone, send: bool) -> Result<()> {
        if !self.available(phone).await? {
            return Ok(());
        }
        let meta = phone.read(None).await?;
        let mark = meta.revision;
        let offer = phone.offer().filter(|o| o.revision == mark);
        let files = phone.files().filter(|f| f.revision == mark);
        let text_offer = phone.text_offer().filter(|t| t.revision == mark);
        let mut send = send;
        if let Some(t) = self.ticket.as_ref() {
            if !bridge::own_document(t) {
                self.ticket = None;
            } else {
                send = false;
                if files.as_ref() != Some(&t.batch)
                    && let Some(old) = self.ticket.take()
                    && let Some(seq) = old.retire().await
                {
                    bridge::cleared_document(seq)
                }
            }
        }
        if phone.supports_images() {
            PENDING.invalidate(offer);
            crate::demand::invalidate_text(text_offer);
        }
        let Some(previous) = self.revision else {
            self.revision = Some(mark);
            signal(self.host, READY)?;
            if phone.supports_images()
                && bridge::document_allowed()
                && !crate::file_link::available().await
                && bridge::document_allowed()
            {
                crate::ipc::item_status(
                    "文字、图片已连接 · 请双击同版文件助手授权唤醒",
                    "neutral",
                    "pause",
                );
            }
            return Ok(());
        };
        if previous != mark {
            // Windows 的延迟提供、旧通知和手机复制可以同时唤醒，只有仍有效的本地新复制才有冲突。
            if send && phone.supports_images() {
                send = bridge::new_local_copy();
            }
            if !send
                && self.config.receive
                && mark > previous
                && !meta.candidate
                && offer.is_none()
                && files.is_none()
                && text_offer.is_none()
                && let Some(message) = phone.skipped_note()
            {
                crate::ipc::explain_skip(message);
            }
            // 同时复制时不把一端的内容强行写到另一端。记录新的基线。
            if send
                || !self.config.receive
                || mark < previous
                || (!meta.candidate && offer.is_none() && files.is_none() && text_offer.is_none())
            {
                self.revision = Some(mark);
                return signal(self.host, SKIP);
            }
            if !self.available(phone).await? {
                return Ok(());
            }
            signal(self.host, BEFORE_READ)?;
            if let Some(doc) = files {
                self.revision = Some(mark);
                if let Some(seq) = bridge::prepare_document() {
                    if !self.available(phone).await? {
                        return Ok(());
                    }
                    self.ticket = Ticket::offer(doc, seq, bridge::document_allowed).await;
                    if let Some(t) = self.ticket.as_ref().filter(|t| bridge::own_document(t)) {
                        crate::ipc::item_status(
                            if offer.is_some() && crate::ipc::local().is_some() {
                                "已登记照片 · 可在画图或文件夹中重复粘贴"
                            } else if t.batch.notes {
                                "已登记备忘录附件 · 可在资源管理器粘贴，内容可能经转换"
                            } else {
                                "已登记文件 · 可在资源管理器重复粘贴"
                            },
                            "ok",
                            "pause",
                        );
                    } else {
                        self.ticket = None;
                        // 本次 OLE 登记未发生且本机没有新复制时，仍可只提供图片。
                        if let Some(picture) = offer
                            && crate::ipc::local().is_some()
                            && bridge::retry_picture(seq)
                        {
                            return bridge::announce_picture(picture);
                        }
                        crate::ipc::item_status(
                            if crate::ipc::local().is_some() {
                                "未登记文件 · 请确认桌面已解锁，再重新复制"
                            } else {
                                "未登记文件 · 请确认同版文件助手已运行，重新复制"
                            },
                            "warn",
                            "pause",
                        );
                    }
                }
                return Ok(());
            }
            if let Some(picture) = offer {
                // 仅登记一项描述。Windows 预览或粘贴索取 DIBV5 时再重新核实两端。
                self.revision = Some(mark);
                return bridge::announce_picture(picture);
            }
            if let Some(t) = text_offer {
                self.revision = Some(mark);
                return bridge::announce_text(t);
            }
            let mut fresh = phone.read(Some(self.config.limit)).await?;
            if fresh.revision != mark {
                return Ok(());
            } // 新一代由下一次事件处理
            if !self.available(phone).await? {
                return Ok(());
            }
            self.revision = Some(mark);
            if let Some(text) = fresh.text.as_mut().filter(|s| valid(s, self.config.limit)) {
                if (self.host)(RECEIVE, text.as_ptr().cast_mut(), text.len() as u32) <= 0 {
                    return Err(Fault::Denied);
                }
            } else {
                signal(self.host, SKIP)?;
            }
        } else if self.config.receive
            && phone.supports_images()
            // 迟到的复制事件可能和取图同时唤醒。仍由自己持有时优先满足正在等待的消费者。
            && (!send || bridge::can_render())
            && let Some(job) = PENDING.claim()
        {
            return self.render(phone, job).await;
        } else if self.config.receive
            && phone.supports_images()
            && (!send || bridge::can_render())
            && let Some(job) = crate::demand::TEXTS.iter().find_map(|slot| slot.claim())
        {
            return self.render_text(phone, job).await;
        } else if send && self.config.send {
            if phone.supports_images() {
                if let Some(seq) = bridge::take_files() {
                    let Some(mut source) =
                        Box::pin(crate::file_link::Copied::open(seq, bridge::files_unchanged))
                            .await
                    else {
                        if bridge::files_unchanged() {
                            crate::ipc::item_status(
                                if crate::ipc::local().is_some() {
                                    "未发送 · 请检查文件类型、目录内容及是否在本机可用"
                                } else {
                                    "未发送 · 请核对同版助手、文件格式和本地可用性"
                                },
                                "warn",
                                "pause",
                            );
                        }
                        return Ok(());
                    };
                    if !self.available(phone).await? {
                        return Ok(());
                    }
                    let preflight = phone.read(None).await?.revision;
                    if preflight != mark {
                        self.revision = Some(preflight);
                        return signal(self.host, SKIP);
                    }
                    if !self.available(phone).await? || !bridge::files_unchanged() {
                        return Ok(());
                    }
                    let completed = Box::pin(phone.put_files(&mut source)).await;
                    let expected: Vec<_> = source.entries.iter().map(|v| (v.uti, v.size)).collect();
                    drop(source);
                    if !self.available(phone).await? {
                        return Ok(());
                    }
                    let after = phone.read(None).await?.revision;
                    let reflected = after == mark.saturating_add(1)
                        && phone
                            .files()
                            .is_some_and(|f| f.revision == after && f.matches(&expected));
                    self.absorb_delivery(mark, after, completed, reflected);
                    if bridge::files_unchanged() {
                        if completed && reflected {
                            signal(self.host, WRITTEN)?;
                            crate::ipc::item_status(
                                "iPhone 已取文件 · 请在支持附件的应用粘贴",
                                "ok",
                                "pause",
                            )
                        } else {
                            crate::ipc::item_status(
                                if completed && after == mark.saturating_add(1) {
                                    "iPhone 已取数据 · 回读格式有变化，请粘贴核对附件"
                                } else {
                                    "手机未确认完整文件 · 请重新复制或使用隔空投送"
                                },
                                "warn",
                                "pause",
                            )
                        }
                    }
                    return Ok(());
                }
                match bridge::take_picture() {
                    bridge::PictureEvent::TryText => (),
                    bridge::PictureEvent::Skip => return Ok(()),
                    bridge::PictureEvent::Send { version } => {
                        // 只交付描述；手机主动请求后才获取原始 GIF/HEIF 或重建像素。
                        if !self.available(phone).await? {
                            return Ok(());
                        }
                        let preflight = phone.read(None).await?.revision;
                        if preflight != mark {
                            self.revision = Some(preflight);
                            return signal(self.host, SKIP);
                        }
                        if !self.available(phone).await? || !bridge::confirm_picture(version) {
                            return Ok(());
                        }
                        let Some(format) = bridge::picture_format(version) else {
                            return Ok(());
                        };
                        let size = Box::pin(phone.provide_picture(version, format)).await?;
                        if !self.available(phone).await? {
                            return Ok(());
                        }
                        let after = phone.read(None).await?.revision;
                        self.absorb_delivery(mark, after, size.is_some(), phone.offer().is_some());
                        if let Some(size) = size
                            && after == mark.saturating_add(1)
                            && phone.offer().is_some_and(|o| {
                                o.revision == after
                                    && o.format == format
                                    && o.size.is_none_or(|n| n == size)
                            })
                        {
                            self.revision = Some(after);
                            signal(self.host, WRITTEN)?;
                        } else if bridge::local_unchanged() {
                            crate::ipc::item_status(
                                if size.is_some() {
                                    "手机已取图，格式发生变化，请粘贴核对"
                                } else {
                                    "图片未交付 · 请检查格式、内存和手机连接"
                                },
                                "warn",
                                "pause",
                            );
                        }
                        return Ok(());
                    }
                }
            }
            if phone.supports_images() {
                if let Some(data) = bridge::take_text() {
                    self.publish_text(phone, &data, mark).await?;
                }
                return Ok(());
            }
            // 只有旧的纯文本测试适配器使用固定暂存区。实际两个入口均直接移动所有权。
            // 在实际发送时才向 Windows 宿主索取当前已获授权版本。
            if self.scratch.is_empty() {
                self.scratch.resize(self.config.limit.min(65536), 0);
            }
            let n = (self.host)(TAKE, self.scratch.as_mut_ptr(), self.scratch.len() as u32);
            if n <= 0 {
                self.scratch.as_mut_slice().zeroize();
                return Ok(());
            }
            if n as usize > self.scratch.len() {
                self.scratch.as_mut_slice().zeroize();
                return Err(Fault::Denied);
            }
            let result = self.publish(phone, n as usize, mark).await;
            self.scratch[..n as usize].zeroize();
            result?;
        }
        Ok(())
    }

    async fn publish(&mut self, phone: &mut impl Phone, n: usize, expected: i64) -> Result<()> {
        let t = std::str::from_utf8(self.scratch.get(..n).ok_or(Fault::Denied)?)
            .map_err(|_| Fault::Denied)?;
        let data = crate::outgoing::Copy::Ready(crate::rich::Text {
            plain: Zeroizing::new(t.to_string()),
            html: None,
            rtf: None,
        });
        self.publish_text(phone, &data, expected).await
    }
    async fn publish_text(
        &mut self,
        phone: &mut impl Phone,
        data: &crate::outgoing::Copy,
        expected: i64,
    ) -> Result<()> {
        if !self.available(phone).await? {
            return Ok(());
        }
        // 手机并无原子条件写接口，尽可能在最后一步重查两端版本。
        let mark = phone.read(None).await?.revision;
        if mark != expected {
            self.revision = Some(mark);
            return signal(self.host, SKIP);
        }
        use crate::outgoing::Copy;
        if let Copy::Ready(v) = data
            && !valid(&v.plain, self.config.limit)
        {
            return Err(Fault::Denied);
        }
        if (self.host)(CONFIRM, std::ptr::null_mut(), 0) <= 0 {
            return Ok(());
        }
        let ok = match data {
            Copy::Ready(v) => Box::pin(phone.write_formatted(v)).await?,
            Copy::Requested(desc) => Box::pin(phone.write_requested(*desc)).await,
        };
        // 先核对新一代的元数据。只发送时禁止请求正文，双向模式再逐字验证。
        if !phone.unlocked().await? {
            self.revision = None;
            return signal(self.host, LOCK);
        }
        signal(self.host, CHECK)?;
        let check = phone.read(None).await?;
        // 如果手机在写入和确认之间又复制了一次，不把用户的新内容当成协议错误或成功回显。
        if check.revision > expected.saturating_add(1) {
            self.revision = Some(check.revision);
            return signal(self.host, SKIP);
        }
        if ok
            && (check.revision <= expected || !check.candidate)
            && matches!(data,Copy::Ready(t) if t.html.is_none() && t.rtf.is_none() && t.plain.len()<=16384)
        {
            return Err(Fault::Incompatible);
        }
        if !ok || check.revision <= expected || !check.candidate {
            if check.revision == expected.saturating_add(1) && check.candidate {
                self.revision = Some(check.revision)
            }
            if bridge::local_unchanged() {
                crate::ipc::item_status(
                    if ok {
                        "iPhone 已请求文字 · 剪贴板格式未确认，请粘贴核对"
                    } else if check.revision == expected.saturating_add(1) && check.candidate {
                        "iPhone 剪贴板有更新 · 未收到完整确认，请粘贴核对"
                    } else {
                        "文字未确认交付 · 请核对格式、解锁状态和网络"
                    },
                    "warn",
                    "pause",
                );
            }
            return Ok(());
        }
        // 大文本与多表示 SET 成功后只检查新一代元数据，不把刚发送的内容再下载一遍。
        if self.config.receive
            && phone.text_offer().is_none()
            && let Copy::Ready(v) = data
            && v.plain.len() <= 16384
        {
            let text = v.plain.as_str();
            signal(self.host, CHECK)?;
            if !phone.unlocked().await? {
                self.revision = None;
                return signal(self.host, LOCK);
            }
            signal(self.host, BEFORE_READ)?;
            let copy = phone.read(Some(self.config.limit)).await?;
            if copy.revision != check.revision {
                self.revision = Some(copy.revision);
                return signal(self.host, SKIP);
            }
            if copy.text.as_deref().map(String::as_str) != Some(text) {
                return Err(Fault::Incompatible);
            }
        }
        self.revision = Some(check.revision);
        signal(self.host, WRITTEN)
    }
}

pub(crate) fn valid(text: &str, limit: usize) -> bool {
    !text.is_empty() && text.len() <= limit && !text.contains('\0')
}

// 手机发出解锁通知会立即唤醒。通知缺席时，只在短暂锁屏阶段加快检查，不轮询剪贴板正文。
fn locked_delay(was_ready: bool, age: Duration) -> u64 {
    if !was_ready {
        return 5000;
    }
    match age.as_secs() {
        0..=5 => 1000,
        6..=20 => 2500,
        _ => 5000,
    }
}
pub(crate) async fn run(
    phone: &mut impl Phone,
    state: &Signals,
    config: Config,
    host: Host,
) -> Result<()> {
    let mut sync = Sync::new(config, host);
    let mut last_change = tokio::time::Instant::now();
    let mut notify_wake = false;
    let mut repeats = 0u32;
    let mut recent_notice = None;
    let mut was_ready = false;
    loop {
        if state.stopping() {
            return Ok(());
        }
        let flags = state.flags.swap(0, Ordering::AcqRel);
        let previous = sync.revision;
        let started = tokio::time::Instant::now();
        // 仅调试构建保留大型未优化 Future，避免压满 Windows 测试线程的栈。
        let step = sync.step(phone, flags & SEND != 0);
        #[cfg(debug_assertions)]
        let step = Box::pin(step);
        crate::body::guarded(step).await.ok_or(Fault::Expired)??;
        // 不把已经关闭的宿主再次调用成“授权拒绝”。本轮真实错误在上方原样返回。
        if state.stopping() {
            return Ok(());
        }
        if previous != sync.revision {
            was_ready |= sync.revision.is_some();
            last_change = tokio::time::Instant::now();
            if sync.revision.is_none() || previous.is_none() {
                recent_notice = None;
            } else if notify_wake && flags & SEND == 0 {
                recent_notice = Some(last_change);
            } else if flags & SEND == 0 {
                // 定时复查捕获了漏报，立即恢复原来较快的节奏。
                recent_notice = None;
            }
            repeats = 0;
        } else if notify_wake {
            repeats = repeats.saturating_add(1).min(5);
        }
        notify_wake = false;
        let mut delay = if sync.revision.is_some() && config.receive {
            timing::poll_delay(last_change.elapsed().as_millis() as u64, config.factor)
        } else if sync.revision.is_none() {
            locked_delay(was_ready, last_change.elapsed())
        } else {
            5000
        };
        // 收到过真实变化时延长兜底间隔。通知无变化时合并突发唤醒，用户实际复制不额外等待。
        if recent_notice.is_some_and(|time| time.elapsed() < Duration::from_secs(15)) {
            delay = delay.max(750);
        }
        let timer = tokio::time::sleep(Duration::from_millis(delay));
        tokio::pin!(timer);
        loop {
            tokio::select! {
                biased;
                _ = state.wake.notified()=>{
                    // 只处理未消费的标志。旧 Notify 许可不能再触发一次元数据拉取。
                    if state.stopping(){return Ok(());}
                    if state.flags.load(Ordering::Acquire)!=0 {break;}
                },
                serve=Ticket::requested(&mut sync.ticket)=>{
                    if let Some(mut ticket)=sync.ticket.take(){
                        if serve && crate::body::guarded(Box::pin(sync.provide(phone,&mut ticket))).await.ok_or(Fault::Expired)?? {
                            sync.ticket=Some(ticket);
                            crate::ipc::item_status("文件已就绪 · 可重复粘贴","ok","pause");
                        }else if serve && bridge::document_allowed(){
                            crate::ipc::item_status("文件未交付 · 请核对解锁、文件格式和网络后重新复制","warn","pause");
                        }else if bridge::document_allowed(){
                            crate::ipc::connected();
                        }
                    }
                    break;
                },
                _ = phone.changed()=>{
                    notify_wake=true;
                    let earliest=started+Duration::from_millis((10u64<<repeats).min(250));
                    if repeats>0 && earliest>tokio::time::Instant::now(){
                        tokio::select! {
                            _=state.wake.notified()=>(),
                            _=tokio::time::sleep_until(earliest)=>()
                        }
                    }
                    break;
                },
                _ = &mut timer=>break
            }
        }
    }
}

#[cfg(test)]
#[path = "../../transport/src/session/tests.rs"]
mod tests;

#[cfg(test)]
mod concurrency {
    use super::*;
    #[test]
    fn repackaged_delivery_cannot_replace_a_local_cut() {
        for (delivered, matching, after, expected) in [
            (true, false, 11, 11),
            (false, true, 11, 11),
            (true, true, 11, 11),
            (false, false, 11, 10),
            (true, true, 12, 10),
            (true, true, 9, 10),
        ] {
            let mut sync = Sync::new(crate::run::config(), host);
            sync.revision = Some(10);
            sync.absorb_delivery(10, after, delivered, matching);
            assert_eq!(sync.revision, Some(expected));
        }
    }
    #[test]
    fn fast_unlock_fallback_is_bounded() {
        assert_eq!(locked_delay(false, Duration::ZERO), 5000);
        assert_eq!(locked_delay(true, Duration::ZERO), 1000);
        assert_eq!(locked_delay(true, Duration::from_secs(9)), 2500);
        assert_eq!(locked_delay(true, Duration::from_secs(30)), 5000);
        assert_eq!(locked_delay(true, Duration::from_secs(181)), 5000);
    }
    thread_local! {static RESULT:std::cell::Cell<u32>=const{std::cell::Cell::new(0)};}
    extern "C" fn host(event: u32, _: *mut u8, _: u32) -> i32 {
        if matches!(event, SKIP | WRITTEN) {
            RESULT.set(event)
        }
        1
    }
    struct CompetingCopy {
        reads: usize,
        change_at: usize,
    }
    impl Phone for CompetingCopy {
        async fn unlocked(&mut self) -> Result<bool> {
            Ok(true)
        }
        async fn write(&mut self, _: &str) -> Result<()> {
            Ok(())
        }
        async fn changed(&mut self) {
            std::future::pending::<()>().await
        }
        async fn read(&mut self, limit: Option<usize>) -> Result<Snapshot> {
            self.reads += 1;
            let changed = self.reads >= self.change_at;
            Ok(Snapshot {
                revision: if self.reads == 1 {
                    7
                } else if changed {
                    9
                } else {
                    8
                },
                candidate: true,
                text: limit.map(|_| Zeroizing::new(if changed { "新内容" } else { "A" }.into())),
            })
        }
    }
    #[tokio::test]
    async fn mobile_copy_during_confirmation_keeps_session_alive() {
        for change_at in 2..=4 {
            RESULT.set(0);
            let mut phone = CompetingCopy {
                reads: 0,
                change_at,
            };
            let mut engine = Sync::new(
                Config {
                    factor: 1,
                    send: true,
                    receive: true,
                    limit: 65536,
                },
                host,
            );
            engine.scratch.push(b'A');
            engine.publish(&mut phone, 1, 7).await.unwrap();
            if change_at == 4 {
                assert_eq!((engine.revision, RESULT.get()), (Some(8), WRITTEN));
            } else {
                assert_eq!((engine.revision, RESULT.get()), (Some(9), SKIP));
                assert_eq!(phone.reads, change_at)
            }
        }
    }
}
