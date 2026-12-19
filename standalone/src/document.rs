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
    pub notes: bool,
}
impl From<Pdf> for Batch {
    fn from(p: Pdf) -> Self {
        Self {
            revision: p.revision,
            notes: p.notes,
            files: vec![File {
                kind: 1,
                size: p.size,
            }],
        }
    }
}
impl Batch {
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
    let mut files = Vec::new();
    files.try_reserve_exact(s.items.len()).ok()?;
    for (i, item) in s.items.iter().enumerate() {
        let [kind] = item.types.as_slice() else {
            return None;
        };
        let [d] = item.data.as_slice() else {
            return None;
        };
        if item.index != i || &d.uti != kind {
            return None;
        }
        let Payload::Promised { size } = d.payload else {
            return None;
        };
        let kind = (1 + TYPES.iter().position(|(_, uti)| uti == kind)?) as u32;
        if s.items.len() == 1 && (kind == 1 || !confirm && matches!(kind, 7 | 8 | 15)) {
            return None;
        }
        let file = File {
            kind,
            size: match size {
                Some(n) => Some(n.try_into().ok()?),
                None => None,
            },
        };
        if !file.valid() {
            return None;
        }
        files.push(file)
    }
    Some(Batch {
        revision,
        files,
        notes: false,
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
