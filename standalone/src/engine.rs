// SPDX-License-Identifier: GPL-2.0-only
//! 只有当前许可、设备与映像状态均匹配后才在已建立的隧道中打开剪贴板。
use crate::{
    Fault, Result, board,
    endpoint::{self, Connected},
    media::{self, Offer},
    pixels::Bytes,
    session::{self, Config, Host, Phone, Signals, Snapshot},
};
use idevice::{
    RsdService,
    core_device::{DataInclusionPolicy as Policy, GENERAL_PASTEBOARD},
};
use std::time::Duration;
use tokio::{sync::mpsc, time::Instant};

// 文件同步开启时，独立版由同一个 OLE 对象同时提供像素和虚拟文件。
// 无文件权限或缺少双格式支持的插件仍可通过原来的延迟位图通道粘贴单图。
fn incoming_files(
    meta: &idevice::core_device::PasteboardSnapshot,
    standalone: bool,
) -> Option<crate::document::Batch> {
    if meta
        .items
        .first()
        .is_some_and(|i| i.types.iter().any(|u| u == media::PHOTO_ID))
    {
        if !standalone && meta.items.len() == 1 {
            return None;
        }
        return crate::document::Batch::photos(meta, |item| {
            let (format, size) = media::photo_item(item)?;
            Some((format.uti(), size))
        });
    }
    crate::document::batch(meta)
}
pub struct Direct {
    session: Connected,
    board: board::Board,
    notices: mpsc::Receiver<()>,
    limit: usize,
    text: Option<crate::rich::Offer>,
    mixed: Option<crate::mixed::Composition>,
    picture: Option<Offer>,
    files: Option<crate::document::Batch>,
    confirming_files: bool,
    skipped: Option<crate::rich::Skipped>,
    network_due: Instant,
}
impl Direct {
    async fn new(
        mut s: Connected,
        limit: usize,
        owner: Option<crate::receipt::Receipt>,
    ) -> Result<Self> {
        if let Some(record) = owner {
            record.validate()?;
            // run::Ready 的构造已经在同一连接上完成挂载与归属核实。
        } else {
            crate::receipt::Receipt::vacant()?;
        }
        let capability = s
            .rsd
            .services
            .get(board::Board::rsd_service_name().as_ref());
        if !capability.is_some_and(|entry| {
            entry.uses_remote_xpc
                && entry.features.as_ref().is_some_and(|items| {
                    items
                        .iter()
                        .any(|v| v == "com.apple.coredevice.feature.pasteboard")
                })
        }) {
            return Err(Fault::ClipboardMissing);
        }
        if !endpoint::unlocked(&mut s.lock).await? {
            return Err(Fault::Locked);
        }
        s.link.scope.current()?;
        let board = board::Board::connect_rsd(&mut s.net, &mut s.rsd)
            .await
            .map_err(|_| Fault::ClipboardOpen)?;
        let notices = board::subscribe(&mut s.net, &mut s.rsd).await;
        Ok(Self {
            session: s,
            board,
            notices,
            limit,
            text: None,
            mixed: None,
            picture: None,
            files: None,
            confirming_files: false,
            skipped: None,
            network_due: Instant::now(),
        })
    }
}
impl Phone for Direct {
    async fn unlocked(&mut self) -> Result<bool> {
        if Instant::now() >= self.network_due {
            self.session.link.scope.current()?;
            self.network_due = Instant::now() + Duration::from_secs(3);
        }
        endpoint::unlocked(&mut self.session.lock).await
    }
    async fn read(&mut self, limit: Option<usize>) -> Result<Snapshot> {
        self.skipped = None;
        if limit.is_some() {
            self.session.link.scope.current()?;
            self.text = None;
            self.mixed = None;
            self.picture = None;
            self.files = None;
            // 只对已经明确确认的小型纯文本取内嵌快照，其余走带版本核对的按需通道。
            return board::pull(&mut self.board, limit.map(|n| n.min(16384)), self.limit).await;
        }
        // 空闲沿用原来同一次 AllPromised 请求，仅辨认格式和声明长度。
        let meta = self
            .board
            .get_with_policy(GENERAL_PASTEBOARD, Policy::AllPromised)
            .await
            .map_err(|_| Fault::Disconnected)?;
        let confirm = std::mem::take(&mut self.confirming_files);
        self.mixed = if confirm {
            None
        } else {
            crate::mixed::inspect(&meta)
        };
        let accepted = self
            .mixed
            .as_ref()
            .map(|m| m.offer)
            .or_else(|| crate::rich::inspect(&meta));
        self.text = accepted.filter(|o| o.delay());
        self.picture = media::inspect(&meta);
        self.files = if crate::gate::plan().files && self.mixed.is_none() {
            if confirm {
                crate::document::batch_for(&meta, true)
            } else {
                incoming_files(&meta, crate::ipc::local().is_some())
            }
        } else {
            None
        };
        if accepted.is_none() && self.picture.is_none() && self.files.is_none() {
            self.skipped = crate::rich::skipped_note(&meta);
        }
        let mut snapshot = board::unpack(meta, None, self.limit)?;
        snapshot.candidate = accepted.is_some() && (snapshot.candidate || self.text.is_some());
        Ok(snapshot)
    }
    async fn write(&mut self, text: &str) -> Result<()> {
        self.session.link.scope.current()?;
        self.board
            .set_text(text, GENERAL_PASTEBOARD)
            .await
            .map_err(|_| Fault::Disconnected)?;

        Ok(())
    }
    async fn write_formatted(&mut self, data: &crate::rich::Text) -> Result<bool> {
        if data.html.is_none() && data.rtf.is_none() && data.plain.len() <= 16384 {
            return self.write(&data.plain).await.map(|_| true);
        }
        let mut src = crate::wire::Memory(data.parts().collect());
        Ok(
            crate::wire::provide(&mut self.session, &mut src, crate::bridge::local_unchanged)
                .await
                .is_some(),
        )
    }
    async fn write_requested(&mut self, data: crate::outgoing::Selection) -> bool {
        crate::wire::provide(
            &mut self.session,
            &mut data.open(),
            crate::bridge::local_unchanged,
        )
        .await
        .is_some()
    }
    fn supports_images(&self) -> bool {
        true
    }
    fn skipped_note(&self) -> Option<&crate::rich::Skipped> {
        self.skipped.as_ref()
    }
    fn text_offer(&self) -> Option<crate::rich::Offer> {
        self.text
    }
    async fn fetch_text(
        &mut self,
        c: crate::rich::Choice,
        live: impl Fn() -> bool,
    ) -> Option<Bytes> {
        if self.text != Some(c.offer) || !live() {
            return None;
        }
        if let Some(mixed) = &self.mixed {
            return mixed.render(&mut self.session, c, live).await;
        }
        let ok = || live();
        if !ok() {
            return None;
        }
        let Some(data) =
            crate::wire::load(&mut self.session, 0, c.source.uti, c.source.size, ok).await
        else {
            if ok() {
                crate::ipc::item_status(
                    "未能从 iPhone 取回文字 · 请保持解锁后重试",
                    "warn",
                    "pause",
                );
            }
            return None;
        };
        if !ok() {
            return None;
        }
        let prepared = if let Some(archive) = c.archive() {
            let html = crate::rich::notes_html(c, data)?;
            let mut slots = Vec::new();
            let clean = crate::markup::notes_html(&html, &mut slots)?;
            if slots.is_empty() {
                Some(clean)
            } else {
                // 在第二次 RESOLVE 之前再核对目标、锁屏和内容代次。交付后由会话层复查。
                if !ok()
                    || !self.unlocked().await.ok()?
                    || self.read(None).await.ok()?.revision != c.offer.revision
                    || self.text != Some(c.offer)
                    || !ok()
                {
                    return None;
                }
                let blob =
                    crate::wire::load(&mut self.session, 0, archive.uti, archive.size, ok).await;
                if !ok() {
                    return None;
                }
                let composed =
                    blob.and_then(|bytes| crate::webarchive::compose(&clean, &slots, &bytes));
                if composed.is_none() && ok() {
                    crate::ipc::item_status(
                        "备忘录图片未匹配 · 仅保留可用的文字和样式",
                        "warn",
                        "pause",
                    );
                }
                Some(composed.unwrap_or(clean))
            }
        } else {
            crate::rich::prepare(c, data)
        };
        if prepared.is_none() && ok() {
            crate::ipc::item_status("文字编码或样式不受支持 · 可试纯文本粘贴", "warn", "pause");
        }
        prepared
    }
    fn offer(&self) -> Option<Offer> {
        self.picture
    }
    async fn fetch(&mut self, offer: Offer) -> Result<Option<Bytes>> {
        if self.picture != Some(offer) {
            return Ok(None);
        }
        self.session.link.scope.current()?;
        // 所有图片都只在 Windows 索取时取一种表示。不会下载照片附带的其他数据。
        let read = crate::wire::load(
            &mut self.session,
            0,
            offer.format.uti(),
            offer.size,
            crate::bridge::can_render,
        );
        Ok(tokio::time::timeout(crate::demand::WAIT, read)
            .await
            .unwrap_or(None))
    }
    fn files(&self) -> Option<crate::document::Batch> {
        self.files.clone()
    }
    async fn fetch_file(
        &mut self,
        index: usize,
        doc: &crate::document::Batch,
        t: &mut crate::file_link::Ticket,
    ) -> Option<()> {
        if self.files.as_ref() != Some(doc) || !t.live() {
            return None;
        }
        let entry = doc.files.get(index)?;
        let (source, uti) = doc.source(index)?;
        crate::wire::download(
            &mut self.session,
            source,
            uti,
            entry.size,
            crate::bridge::document_allowed,
            t,
        )
        .await
    }
    async fn put_files(&mut self, files: &mut crate::file_link::Copied) -> bool {
        let ok = crate::wire::provide(&mut self.session, files, crate::bridge::files_unchanged)
            .await
            .is_some();
        self.confirming_files = true;
        ok
    }
    async fn provide_picture(
        &mut self,
        version: u32,
        format: media::Format,
    ) -> Result<Option<usize>> {
        let mut pic = PendingPicture {
            version,
            format,
            body: None,
        };
        let ok =
            crate::wire::provide(&mut self.session, &mut pic, crate::bridge::local_unchanged).await;
        Ok(ok.and_then(|_| pic.body.map(|v| v.len())))
    }
    async fn changed(&mut self) {
        if self.notices.recv().await.is_none() {
            std::future::pending::<()>().await;
        }
    }
}
use crate::body::{Part, Source};
// 此结构创建时不读取 WIC 像素，也不获取 HGLOBAL。手机请求后才有临时正文。
struct PendingPicture {
    version: u32,
    format: media::Format,
    body: Option<Bytes>,
}
impl Source for PendingPicture {
    fn parts(&self) -> Vec<Part> {
        vec![Part {
            index: 0,
            uti: self.format.uti(),
            size: 0,
        }]
    }
    fn declared(&self, _: Part) -> Option<usize> {
        None
    }
    fn length(&self, _: Part) -> Option<usize> {
        Some(self.body.as_ref()?.len())
    }
    async fn start(&mut self, _: Part) -> Option<()> {
        self.body = Some(crate::bridge::picture_bytes(self.version, self.format)?);
        Some(())
    }
    async fn read(&mut self, _: Part, at: usize, buf: &mut [u8]) -> Option<()> {
        buf.copy_from_slice(self.body.as_ref()?.get(at..at + buf.len())?);
        Some(())
    }
}
// 与内存协议回放共用同一个取图入口，实际会话的身份及链路检查仍在 Direct 内执行。
#[cfg(test)]
pub(crate) async fn fetch_image<T: idevice::ReadWrite>(
    board: &mut idevice::core_device::PasteboardServiceClient<T>,
    offer: Offer,
) -> Result<Option<Bytes>> {
    if offer.format == media::Format::NotesPng {
        return Ok(None);
    }
    // 使用带阈值快照，避免 RESOLVE 在对端内容更换后无界下载新版本。
    let threshold = offer
        .size
        .unwrap_or(crate::resource::DATA)
        .min(crate::resource::DATA)
        + 1;
    let s = board
        .get_with_policy(GENERAL_PASTEBOARD, Policy::Threshold(threshold as i64))
        .await
        .map_err(|_| Fault::Disconnected)?;
    Ok(media::image_from(s, offer))
}
pub(crate) async fn run(
    s: crate::run::Ready,
    config: Config,
    host: Host,
    state: &Signals,
    owner: Option<crate::receipt::Receipt>,
) -> Result<()> {
    let mut phone = tokio::time::timeout(
        Duration::from_secs(18),
        Direct::new(s.into_phone(), config.limit, owner),
    )
    .await
    .map_err(|_| Fault::Expired)??;
    session::run(&mut phone, state, config, host).await
}

#[cfg(test)]
mod photo_tests {
    use super::*;
    use idevice::core_device::{
        GENERAL_PASTEBOARD, PasteboardEntry, PasteboardItem, PasteboardPayload, PasteboardSnapshot,
    };
    fn photo(index: usize, uti: &str) -> PasteboardItem {
        let types = vec![uti.to_owned(), media::PHOTO_ID.to_owned()];
        PasteboardItem {
            index,
            data: types
                .iter()
                .map(|tag| PasteboardEntry {
                    uti: tag.to_owned(),
                    payload: PasteboardPayload::Promised { size: None },
                })
                .collect(),
            types,
        }
    }
    #[test]
    fn photos_single_is_both_dib_and_jpg_without_reading_identifier() {
        let mut meta = PasteboardSnapshot {
            change_count: Some(41),
            pasteboard_name: Some(GENERAL_PASTEBOARD.to_owned()),
            items: vec![photo(0, "public.jpeg")],
        };
        let picture = media::inspect(&meta).unwrap();
        assert_eq!(picture.format, media::Format::Jpeg);
        let batch = incoming_files(&meta, true).unwrap();
        assert_eq!(batch.revision, picture.revision);
        assert_eq!(batch.source(0), Some((0, "public.jpeg")));
        assert_eq!(batch.source(1), None);
        assert!(batch.files[0].is_image());
        assert!(incoming_files(&meta, false).is_none());
        meta.items.push(photo(1, "public.heic"));
        let many = incoming_files(&meta, true).unwrap();
        assert!(media::inspect(&meta).is_none());
        assert_eq!(many.source(0), Some((0, "public.jpeg")));
        assert_eq!(many.source(1), Some((1, "public.heic")));
        assert_eq!(many.files.len(), 2);
        meta.items[1].index = 0;
        assert!(incoming_files(&meta, true).is_none());
        meta.items[1] = photo(1, "public.file-url");
        assert!(incoming_files(&meta, true).is_none());
        meta.items.truncate(1);
        meta.pasteboard_name = Some("other".to_owned());
        assert!(incoming_files(&meta, true).is_none());
        assert!(media::inspect(&meta).is_none());
    }
}
