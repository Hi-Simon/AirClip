// SPDX-License-Identifier: GPL-2.0-only
//! 校验承诺的文件批次。文件名由电脑生成，不解析手机 URL、文件引用或笔记富文本。
#[cfg(test)]
use crate::pixels::Bytes;
use idevice::core_device::{
    GENERAL_PASTEBOARD as GENERAL, PasteboardPayload as Payload, PasteboardSnapshot,
};
include!(concat!(env!("OUT_DIR"), "/kinds.rs"));
// 仅限制目录描述大小，防止无效元数据耗尽 OLE 与 XPC 控制区。与文件字节数无关。
pub const MAX_ITEMS: usize = 1024;
pub const PDF: &str = "com.adobe.pdf";
const NOTES: &str = "com.apple.notes.richtext";
pub const MAX_PDF: usize = crate::resource::DATA;
#[derive(Clone, Copy, Eq, PartialEq, Debug)]
pub struct Pdf {
    pub revision: i64,
    pub size: Option<usize>,
    pub notes: bool,
}
pub fn inspect(s: &PasteboardSnapshot) -> Option<Pdf> {
    let revision = s.change_count.filter(|r| *r >= 0)?;
    if s.pasteboard_name.as_deref().is_some_and(|n| n != GENERAL) {
        return None;
    }
    let [item] = s.items.as_slice() else {
        return None;
    };
    let notes = item.types.len() == 2 && item.types.iter().any(|t| t == NOTES);
    if item.index != 0
        || (!notes && item.types.len() != 1)
        || !item.types.iter().any(|t| t == PDF)
        || item.data.len() != item.types.len()
    {
        return None;
    }
    let mut size = None;
    for (i, e) in item.data.iter().enumerate() {
        if !item.types.contains(&e.uti) || item.data[..i].iter().any(|a| a.uti == e.uti) {
            return None;
        }
        let Payload::Promised { size: n } = e.payload else {
            return None;
        };
        if notes && n.is_some() {
            return None;
        }
        if e.uti == PDF
            && let Some(n) = n
        {
            let length = usize::try_from(n).ok()?;
            if !(15..=MAX_PDF).contains(&length) {
                return None;
            }
            size = Some(length);
        }
    }
    Some(Pdf {
        revision,
        size,
        notes,
    })
}
// 最低限度的封装检查，不能判定文件安全或与导入备忘录之前逐字节相同。
pub fn valid(offer: Pdf, body: &[u8]) -> bool {
    (15..=MAX_PDF).contains(&body.len())
        && offer.size.is_none_or(|n| n == body.len())
        && body.starts_with(b"%PDF-")
        && matches!(body[5], b'1' | b'2')
        && body[6] == b'.'
        && body[7].is_ascii_digit()
        && matches!(body[8], b'\r' | b'\n')
        && body.trim_ascii_end().ends_with(b"%%EOF")
}
#[cfg(test)]
pub fn decode(offer: Pdf, mut reply: plist::Value) -> Option<Bytes> {
    let dict = reply.as_dictionary_mut()?;
    let plist::Value::Data(body) = dict.remove("data")? else {
        return None;
    };
    let content = Bytes::new(body);
    if dict.get("command").and_then(plist::Value::as_string) != Some("DATA")
        || ["error", "errorCode", "cferr"].iter().any(|k| {
            dict.get(k)
                .is_some_and(|x| x.as_signed_integer() != Some(0) && x.as_boolean() != Some(false))
        })
        || !valid(offer, &content)
    {
        return None;
    }
    Some(content)
}

// 通过带预算的短连接只请求一次 com.adobe.pdf。先重新比对代次和表示形式，绝不取附属内容。
#[cfg(test)]
pub async fn fetch<T: idevice::ReadWrite>(
    b: &mut idevice::core_device::PasteboardServiceClient<T>,
    pdf: Pdf,
    live: impl Fn() -> bool,
) -> Option<Bytes> {
    use idevice::core_device::DataInclusionPolicy;
    use zeroize::Zeroize;
    if !live() {
        return None;
    }
    let mut s = b
        .get_with_policy(GENERAL, DataInclusionPolicy::AllPromised)
        .await
        .ok()?;
    let same = inspect(&s) == Some(pdf);
    for item in &mut s.items {
        for d in &mut item.data {
            if let Payload::Inline(v) = &mut d.payload {
                v.zeroize()
            }
        }
    }
    if !same || !live() {
        return None;
    }
    let data = decode(pdf, b.resolve_raw(GENERAL, 0, PDF).await.ok()?)?;
    live().then_some(data)
}

#[derive(Clone, Copy, Eq, PartialEq, Debug)]
pub struct File {
    pub kind: u32,
    pub size: Option<usize>,
}
impl File {
    pub(crate) fn is_image(self) -> bool {
        matches!(self.kind, 7..=10 | 18)
    }
    pub fn uti(self) -> Option<&'static str> {
        Some(TYPES.get(self.kind.checked_sub(1)? as usize)?.1)
    }
    pub fn valid(self) -> bool {
        self.uti().is_some()
            && self.size.is_none_or(|n| {
                n <= crate::resource::DATA
                    && match self.kind {
                        1 => n >= 15,
                        15..=17 => true,
                        _ => n > 0,
                    }
            })
    }
}
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct Batch {
    pub revision: i64,
    pub files: Vec<File>,
    // 单个实况条目可公开两种资源。按源索引和精确 UTI 取用，不拼接设备路径。
    sources: Vec<(usize, &'static str)>,
    pub notes: bool,
}
impl From<Pdf> for Batch {
    fn from(p: Pdf) -> Self {
        Self {
            revision: p.revision,
            notes: p.notes,
            sources: Vec::new(),
            files: vec![File {
                kind: 1,
                size: p.size,
            }],
        }
    }
}
impl Batch {
    // 一项照片只映射成一个可验证的公开图片文件，顺序与手机条目严格一一对应。
    pub(crate) fn photos(
        s: &PasteboardSnapshot,
        public: impl Fn(&idevice::core_device::PasteboardItem) -> Option<(&'static str, Option<usize>)>,
    ) -> Option<Self> {
        let revision = s.change_count.filter(|r| *r >= 0)?;
        if !(1..=MAX_ITEMS).contains(&s.items.len())
            || s.pasteboard_name.as_deref().is_some_and(|v| v != GENERAL)
        {
            return None;
        }
        let mut files = Vec::new();
        files.try_reserve_exact(s.items.len()).ok()?;
        for (i, item) in s.items.iter().enumerate() {
            let (uti, size) = public(item)?;
            let kind = (TYPES.iter().position(|(_, u)| *u == uti)? + 1) as u32;
            let file = File { kind, size };
            if item.index != i || !file.is_image() || !file.valid() {
                return None;
            }
            files.push(file);
        }
        Some(Self {
            revision,
            files,
            sources: Vec::new(),
            notes: false,
        })
    }
    pub fn source(&self, index: usize) -> Option<(usize, &'static str)> {
        let file = self.files.get(index)?;
        if self.sources.is_empty() {
            Some((index, file.uti()?))
        } else {
            self.sources.get(index).copied()
        }
    }
    pub fn matches(&self, expected: &[(&str, usize)]) -> bool {
        !self.notes
            && self.files.len() == expected.len()
            && self.files.iter().zip(expected).all(|(file, (uti, len))| {
                file.uti() == Some(*uti) && file.size.is_none_or(|n| n == *len)
            })
    }
    pub fn pdf(&self) -> Option<Pdf> {
        let [file] = self.files.as_slice() else {
            return None;
        };
        (file.kind == 1).then_some(Pdf {
            revision: self.revision,
            size: file.size,
            notes: self.notes,
        })
    }
}
// 单张图片和普通文本由原有格式处理。绝不追踪手机路径、云盘 URL 或取附件外的私人字段。
pub fn batch(s: &PasteboardSnapshot) -> Option<Batch> {
    batch_for(s, false)
}
// Windows 文件可能被手机作为图片或文本接收。确认时允许这些表示，手机主动复制时仍走各自通道。
pub fn batch_for(s: &PasteboardSnapshot, confirm: bool) -> Option<Batch> {
    if let Some(pdf) = inspect(s) {
        return Some(pdf.into());
    }
    let revision = s.change_count.filter(|r| *r >= 0)?;
    if s.items.is_empty()
        || s.items.len() > MAX_ITEMS
        || s.pasteboard_name.as_deref().is_some_and(|v| v != GENERAL)
    {
        return None;
    }
    const STILL: [&str; 3] = ["public.heic", "public.heif", "public.jpeg"];
    const MOV: &str = "com.apple.quicktime-movie";
    const LIVE: &str = "com.apple.live-photo";
    const BUNDLE: &str = "com.apple.live-photo-bundle";
    const FOLDER: &str = "public.folder";
    const ZIP: &str = "public.zip-archive";
    const FILES_NODE: &str = "com.apple.DocumentManager.FINode.File";
    let (mut files, mut sources) = (Vec::new(), Vec::new());
    let mut notes = false;
    files.try_reserve_exact(s.items.len()).ok()?;
    sources.try_reserve_exact(s.items.len()).ok()?;
    for (i, item) in s.items.iter().enumerate() {
        if item.index!=i || item.types.is_empty() || item.types.len()>8 || item.types.len()!=item.data.len() ||
          item.types.iter().enumerate().any(|(j,t)|item.types[..j].contains(t)) ||
          item.data.iter().enumerate().any(|(j,d)|!item.types.contains(&d.uti)||
              item.data[..j].iter().any(|v|v.uti==d.uti)||
              !matches!(d.payload,Payload::Promised{size} if size.is_none_or(|n|n>=0&&(n as u64)<=crate::resource::DATA as u64))) {
            return None;
        }
        let has = |tag: &str| item.types.iter().any(|t| t == tag);
        let only = |allowed: &[&str]| item.types.iter().all(|t| allowed.contains(&t.as_str()));
        let mut push = |source: &'static str, output: &str| -> Option<()> {
            if files.len() >= MAX_ITEMS {
                return None;
            }
            let d = item.data.iter().find(|d| d.uti == source)?;
            let Payload::Promised { size } = d.payload else {
                return None;
            };
            let file = File {
                kind: (TYPES.iter().position(|(_, u)| *u == output)? + 1) as u32,
                size: size.map(|n| n as usize),
            };
            if !file.valid() {
                return None;
            }
            files.push(file);
            sources.push((i, source));
            Some(())
        };
        if has(PDF) && only(&[PDF, NOTES, "public.png", "public.jpeg"]) {
            notes |= has(NOTES);
            push(PDF, PDF)?;
        } else if has(ZIP) && has(NOTES) && only(&[ZIP, NOTES, "public.png", "public.jpeg"]) {
            // 和 PDF 一样，仅取明确提供的 ZIP。笔记本身、缩略图和来源路径均不取用。
            notes = true;
            push(ZIP, ZIP)?;
        } else if item.types.len() == 2 && has(ZIP) && has(FILES_NODE) {
            // 「文件」单独复制 ZIP 会附带文件管理器的内部记录。两个声明已经检查过，
            // 只选择公开 ZIP。不要请求、解析或追踪内部记录，也不放宽其他格式。
            push(ZIP, ZIP)?;
        } else if (has(FOLDER) || has(ZIP)) && only(&[FOLDER, ZIP]) {
            // 只接收可独立交付的 ZIP。即使声称是目录也必须通过文件助手的容器签名检查。
            push(if has(ZIP) { ZIP } else { FOLDER }, ZIP)?;
        } else if (has(MOV) || has(LIVE) || has(BUNDLE))
            && only(&[
                LIVE,
                BUNDLE,
                MOV,
                "public.jpeg",
                "public.heic",
                "public.heif",
                "public.png",
                "public.image",
            ])
        {
            let still = STILL.iter().copied().find(|u| has(u));
            if let Some(still) = still.filter(|_| has(MOV)) {
                push(still, still)?;
                push(MOV, MOV)?;
            } else if has(BUNDLE) || has(LIVE) {
                push(if has(BUNDLE) { BUNDLE } else { LIVE }, LIVE)?;
            } else if item.types.len() == 1 {
                push(MOV, MOV)?;
            } else {
                return None;
            }
        } else if let [tag] = item.types.as_slice() {
            let (id, (_, uti)) = TYPES.iter().enumerate().find(|(_, (_, uti))| *uti == tag)?;
            if !confirm && s.items.len() == 1 && matches!(id + 1, 7..=10 | 15 | 18) {
                return None;
            }
            push(uti, uti)?;
        } else {
            return None;
        }
    }
    Some(Batch {
        revision,
        files,
        sources,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use idevice::core_device::{PasteboardEntry, PasteboardItem};
    const BODY: &[u8] = b"%PDF-1.7\n1 0 obj\nendobj\n%%EOF\r\n";
    fn sample(tags: &[&str], size: Option<i64>) -> PasteboardSnapshot {
        PasteboardSnapshot {
            change_count: Some(8),
            pasteboard_name: Some(GENERAL.into()),
            items: vec![PasteboardItem {
                index: 0,
                types: tags.iter().map(|t| (*t).into()).collect(),
                data: tags
                    .iter()
                    .map(|t| PasteboardEntry {
                        uti: (*t).into(),
                        payload: Payload::Promised { size },
                    })
                    .collect(),
            }],
        }
    }
    #[test]
    fn archive_in_notes_requires_a_public_zip_and_never_uses_the_preview() {
        const ZIP: &str = "public.zip-archive";
        for tags in [
            vec![NOTES, ZIP],
            vec![ZIP, "public.png", NOTES],
            vec!["public.jpeg", NOTES, ZIP],
        ] {
            let doc = batch(&sample(&tags, None)).unwrap();
            assert_eq!(doc.files.len(), 1);
            assert_eq!(doc.source(0), Some((0, ZIP)));
            assert!(doc.notes && doc.pdf().is_none());
        }
        for t in [
            "public.file-url",
            "org.nspasteboard.ConcealedType",
            "public.data",
            "unknown",
            "public.text",
            "public.folder",
            ZIP,
        ] {
            assert!(batch(&sample(&[NOTES, ZIP, t], None)).is_none());
        }
        assert!(batch(&sample(&[NOTES, "public.folder"], None)).is_none());
        assert!(batch(&sample(&[NOTES, ZIP], Some(0))).is_none());
    }
    #[test]
    fn files_uses_the_public_zip_only_and_rejects_unknown_sidecars() {
        const ZIP: &str = "public.zip-archive";
        const TAG: &str = "com.apple.DocumentManager.FINode.File";
        for types in [[ZIP, TAG], [TAG, ZIP]] {
            let mut meta = sample(&types, None);
            meta.items[0].data.reverse();
            let plan = batch(&meta).unwrap();
            assert_eq!(plan.files.len(), 1);
            assert_eq!(plan.source(0), Some((0, ZIP)));
            assert_eq!(plan.files[0].uti(), Some(ZIP));
            assert_eq!(plan.source(1), None);
            assert!(!plan.notes);
            assert!(crate::rich::inspect(&meta).is_none());
            assert!(crate::media::inspect(&meta).is_none());
        }
        for blocked in [
            "org.nspasteboard.ConcealedType",
            "public.file-url",
            "public.url",
            "com.apple.unknown",
            NOTES,
            ZIP,
            TAG,
            "public.data",
        ] {
            assert!(batch(&sample(&[ZIP, TAG, blocked], None)).is_none());
        }
        for types in [
            &[TAG][..],
            &[TAG, "public.folder"],
            &[TAG, "public.data"],
            &[TAG, "public.file-url"],
            &[ZIP, "com.apple.unknown"],
        ] {
            assert!(batch(&sample(types, None)).is_none());
        }
        for i in 0..2 {
            let mut meta = sample(&[ZIP, TAG], None);
            meta.items[0].data[i].payload = Payload::Inline(vec![1]);
            assert!(batch(&meta).is_none());
            meta.items[0].data[i].payload = Payload::Promised { size: Some(-1) };
            assert!(batch(&meta).is_none());
            meta.items[0].data.remove(i);
            assert!(batch(&meta).is_none());
        }
    }
    #[test]
    fn only_the_advertised_pdf_and_exact_notes_pair() {
        let direct = inspect(&sample(&[PDF], Some(1811))).unwrap();
        assert_eq!(
            (direct.notes, direct.size, direct.revision),
            (false, Some(1811), 8)
        );
        assert!(inspect(&sample(&[PDF], None)).is_some());
        for tags in [[PDF, NOTES], [NOTES, PDF]] {
            assert!(inspect(&sample(&tags, None)).unwrap().notes);
            assert!(inspect(&sample(&tags, Some(2000))).is_none())
        }
        for tag in [
            PDF,
            "public.file-url",
            "public.url",
            "public.utf8-plain-text",
            "org.nspasteboard.ConcealedType",
            "public.png",
            "com.apple.flat-rtfd",
            "public.data",
        ] {
            assert!(inspect(&sample(&[PDF, tag], None)).is_none())
        }
        for n in [-1, 0, 1, (MAX_PDF + 1) as i64, i64::MAX] {
            assert!(inspect(&sample(&[PDF], Some(n))).is_none())
        }
        let mut a = sample(&[PDF, NOTES], None);
        a.items[0].data[1].uti = PDF.into();
        assert!(inspect(&a).is_none());
        let mut a = sample(&[PDF], None);
        a.items[0].data[0].payload = Payload::Inline(BODY.to_vec());
        assert!(inspect(&a).is_none());
        let mut a = sample(&[PDF], None);
        a.items.push(a.items[0].clone());
        assert!(inspect(&a).is_none());
        let mut a = sample(&[PDF], None);
        a.pasteboard_name = Some("other".into());
        assert!(inspect(&a).is_none());
    }
    #[test]
    fn multi_notes_pdf_and_live_pair_keep_exact_request_indices() {
        let mut p = sample(&[PDF, NOTES], None);
        let mut b = sample(
            &[
                "com.apple.live-photo",
                "public.heic",
                "com.apple.quicktime-movie",
            ],
            None,
        )
        .items
        .remove(0);
        b.index = 1;
        p.items.push(b);
        let batch1 = batch(&p).unwrap();
        assert!(batch1.notes);
        assert_eq!(batch1.source(0), Some((0, PDF)));
        assert_eq!(batch1.source(1), Some((1, "public.heic")));
        assert_eq!(batch1.source(2), Some((1, "com.apple.quicktime-movie")));
        assert_eq!(batch1.source(3), None);
        assert_eq!(
            batch(&sample(&["public.folder", "public.zip-archive"], None))
                .unwrap()
                .source(0),
            Some((0, "public.zip-archive"))
        );
        for t in [
            "org.nspasteboard.ConcealedType",
            "public.file-url",
            "unknown",
        ] {
            assert!(batch(&sample(&[PDF, t], None)).is_none());
            assert!(
                batch(&sample(
                    &[
                        "com.apple.live-photo",
                        "public.heic",
                        "com.apple.quicktime-movie",
                        t
                    ],
                    None
                ))
                .is_none()
            );
            assert!(batch(&sample(&["public.folder", t], None)).is_none());
        }
        for t in ["com.compuserve.gif", "public.heic", "public.heif"] {
            assert!(batch(&sample(&[t], None)).is_none());
            assert!(
                batch_for(&sample(&[t], Some(256)), true)
                    .unwrap()
                    .matches(&[(t, 256)])
            );
        }
    }
    #[test]
    fn batches_use_checked_types_and_indices() {
        let mut s = sample(&[PDF], Some(27_100_000));
        let mut extra = sample(&[TYPES[1].1], Some(128)).items.remove(0);
        extra.index = 1;
        s.items.push(extra);
        let valid = batch(&s).unwrap();
        assert_eq!(valid.files.len(), 2);
        assert_eq!(valid.files[1].kind, 2);
        assert!(valid.matches(&[(PDF, 27_100_000), (TYPES[1].1, 128)]));
        assert!(!valid.matches(&[(PDF, 27_100_000), (TYPES[1].1, 127)]));
        assert!(!valid.matches(&[(PDF, 27_100_000)]));
        for t in ["public.jpeg", "public.utf8-plain-text", "public.png"] {
            let snap = sample(&[t], Some(100));
            assert!(batch(&snap).is_none());
            assert!(batch_for(&snap, true).unwrap().matches(&[(t, 100)]))
        }
        s.items[1].index = 0;
        assert!(batch(&s).is_none());
        for t in [
            "public.file-url",
            "public.url",
            "com.microsoft.windows-executable",
            "public.data",
            "private",
        ] {
            assert!(batch(&sample(&[t], None)).is_none());
        }
        assert_eq!(TYPES[0], ("pdf", PDF));
        for (i, v) in TYPES.iter().enumerate() {
            assert!(!TYPES[..i].iter().any(|t| t.0 == v.0 || t.1 == v.1));
        }
    }
    #[test]
    fn reject_corrupt_truncated_and_error_replies() {
        let a = inspect(&sample(&[PDF], Some(BODY.len() as i64))).unwrap();
        assert!(valid(a, BODY));
        for b in [
            b"MZ......\n......%%EOF".as_slice(),
            b"%PDF-1.7\n%%EOF\nunexpected",
            b"%PDF-1.7\ntruncated",
        ] {
            assert!(!valid(Pdf { size: None, ..a }, b))
        }
        assert!(!valid(a, &[BODY, b" "].concat()));
        let mut d = plist::Dictionary::new();
        d.insert("command".into(), "DATA".into());
        d.insert("data".into(), plist::Value::Data(BODY.to_vec()));
        assert!(decode(a, d.clone().into()).is_some());
        d.insert("error".into(), true.into());
        assert!(decode(a, d.into()).is_none());
    }
}
