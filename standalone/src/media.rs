// SPDX-License-Identifier: GPL-2.0-only
//! 只解析单项图片。复制文件的 URL / 引用 / 私有描述符都不能代表文件内容。
use crate::pixels::{Bytes, MAX_WIRE};
use idevice::core_device::{GENERAL_PASTEBOARD, PasteboardPayload as Payload, PasteboardSnapshot};
use zeroize::Zeroize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Png,
    // 备忘录只复制单张 PNG 时也同时声明专有富文本。只准单独索取 PNG。
    NotesPng,
    Jpeg,
    Gif,
    Heic,
    Heif,
}
impl Format {
    pub fn native(self) -> bool {
        matches!(self, Self::Gif | Self::Heic | Self::Heif)
    }
    pub fn codec(self) -> crate::pixels::Codec {
        use crate::pixels::Codec;
        match self {
            Self::Jpeg => Codec::Jpeg,
            Self::Png | Self::NotesPng => Codec::Png,
            Self::Gif => Codec::Gif,
            Self::Heic | Self::Heif => Codec::Heif,
        }
    }
    pub fn uti(self) -> &'static str {
        match self {
            Self::Png | Self::NotesPng => "public.png",
            Self::Jpeg => "public.jpeg",
            Self::Gif => "com.compuserve.gif",
            Self::Heic => "public.heic",
            Self::Heif => "public.heif",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offer {
    pub revision: i64,
    pub format: Format,
    pub size: Option<usize>,
}
pub(crate) const PHOTO_ID: &str = "com.apple.mobileslideshow.asset.localidentifier";
// 「照片 → 拷贝照片」的内部标识仅用于识别这个组合，绝不作为内容来源。
// 两个不同的承诺必须恰好对应两个声明。只向设备索取公开图像。
pub(crate) fn photo_item(
    item: &idevice::core_device::PasteboardItem,
) -> Option<(Format, Option<usize>)> {
    let [a, b] = item.types.as_slice() else {
        return None;
    };
    let public = match (a.as_str(), b.as_str()) {
        (PHOTO_ID, other) | (other, PHOTO_ID) => other,
        _ => return None,
    };
    let format = match public {
        "public.jpeg" => Format::Jpeg,
        "public.png" => Format::Png,
        "public.heic" => Format::Heic,
        "public.heif" => Format::Heif,
        "com.compuserve.gif" => Format::Gif,
        _ => return None,
    };
    let [x, y] = item.data.as_slice() else {
        return None;
    };
    let (image, id) = if x.uti == public { (x, y) } else { (y, x) };
    if image.uti != public
        || id.uti != PHOTO_ID
        || !matches!(id.payload, Payload::Promised { size } if size.is_none_or(|n| (0..=MAX_WIRE as i64).contains(&n)))
    {
        return None;
    }
    let size = match image.payload {
        Payload::Promised { size: None } => None,
        Payload::Promised { size: Some(n) } if (1..=MAX_WIRE as i64).contains(&n) => {
            Some(n as usize)
        }
        _ => return None,
    };
    Some((format, size))
}
pub fn inspect(s: &PasteboardSnapshot) -> Option<Offer> {
    let revision = s.change_count.filter(|r| *r >= 0)?;
    if s.pasteboard_name
        .as_deref()
        .is_some_and(|name| name != GENERAL_PASTEBOARD)
    {
        return None;
    }
    let [item] = s.items.as_slice() else {
        return None;
    };
    if item.index != 0
        || item.types.is_empty()
        || item.types.len() > 7
        || item.data.len() > item.types.len()
    {
        return None;
    }
    if let Some((format, size)) = photo_item(item) {
        return Some(Offer {
            revision,
            format,
            size,
        });
    }
    const NOTE: &str = "com.apple.notes.richtext";
    let notes = item.types.len() == 2
        && item.data.len() == 2
        && item.types.iter().any(|x| x == NOTE)
        && item.types.iter().any(|x| x == Format::Png.uti());
    for (i, uti) in item.types.iter().enumerate() {
        if notes && uti == NOTE {
            continue;
        }
        if !matches!(
            uti.as_str(),
            "public.png"
                | "public.jpeg"
                | "public.image"
                | "public.tiff"
                | "public.heic"
                | "public.heif"
                | "com.compuserve.gif"
        ) || item.types[..i].contains(uti)
        {
            return None;
        }
    }
    for (i, entry) in item.data.iter().enumerate() {
        if !item.types.contains(&entry.uti)
            || item.data[..i].iter().any(|e| e.uti == entry.uti)
            || matches!(
                entry.payload,
                Payload::Error(_) | Payload::Promised { size: Some(..=-1) }
            )
        {
            return None;
        }
    }
    if notes {
        // 只接受实机验证的两项承诺，不能把混排、文件引用、未知内容降级成可取图片。
        if !item
            .data
            .iter()
            .all(|e| matches!(e.payload, Payload::Promised { size: None }))
        {
            return None;
        }
        return Some(Offer {
            revision,
            format: Format::NotesPng,
            size: None,
        });
    }
    for format in [
        Format::Gif,
        Format::Heic,
        Format::Heif,
        Format::Png,
        Format::Jpeg,
    ] {
        if !item.types.iter().any(|s| s == format.uti()) {
            continue;
        }
        let size = match item
            .data
            .iter()
            .find(|d| d.uti == format.uti())
            .map(|d| &d.payload)
        {
            Some(Payload::Inline(b)) => Some(b.len()),
            Some(Payload::Promised { size: Some(n) }) if *n > 0 => Some(*n as usize),
            _ => None,
        };
        if size.is_some_and(|n| n == 0 || n > MAX_WIRE) {
            continue;
        }
        return Some(Offer {
            revision,
            format,
            size,
        });
    }
    None
}
#[allow(dead_code)]
pub fn image_from(mut s: PasteboardSnapshot, offer: Offer) -> Option<Bytes> {
    let mut out = None;
    if offer.format != Format::NotesPng
        && let Some(next) = inspect(&s)
        && next.revision == offer.revision
        && next.format == offer.format
        && let Some(data) = s.items[0]
            .data
            .iter_mut()
            .find(|d| d.uti == offer.format.uti())
        && let Payload::Inline(b) = &mut data.payload
        && !b.is_empty()
        && b.len() <= MAX_WIRE
        && offer.size.is_none_or(|n| n == b.len())
    {
        out = Some(Bytes::new(std::mem::take(b)))
    }
    for item in &mut s.items {
        for d in &mut item.data {
            if let Payload::Inline(b) = &mut d.payload {
                b.zeroize()
            }
        }
    }
    out
}
#[cfg(test)]
mod tests {
    use super::*;
    use idevice::core_device::{PasteboardEntry, PasteboardItem};
    fn item(tags: &[&str], size: Option<i64>) -> PasteboardSnapshot {
        PasteboardSnapshot {
            change_count: Some(8),
            pasteboard_name: Some("general".into()),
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
    fn photos_exposes_only_one_public_image() {
        for format in [
            Format::Jpeg,
            Format::Png,
            Format::Heic,
            Format::Heif,
            Format::Gif,
        ] {
            for size in [None, Some(2633)] {
                let mut s = item(&[format.uti(), PHOTO_ID], size);
                for _ in 0..2 {
                    let found = inspect(&s).unwrap();
                    assert_eq!(found.format, format);
                    assert_eq!(found.size, size.map(|n| n as usize));
                    s.items[0].types.reverse();
                }
                s.items[0].data.reverse();
                assert_eq!(inspect(&s).unwrap().format, format);
                s.items[0].data[0].payload = Payload::Inline(vec![0; 4]);
                assert!(inspect(&s).is_none());
            }
        }
        for extra in [
            "public.file-url",
            "public.url",
            "public.utf8-plain-text",
            "org.nspasteboard.ConcealedType",
            "com.apple.notes.richtext",
            PHOTO_ID,
        ] {
            assert!(inspect(&item(&["public.jpeg", PHOTO_ID, extra], None)).is_none());
            assert!(inspect(&item(&[extra, PHOTO_ID], None)).is_none());
        }
        for n in [-2, 0, (MAX_WIRE + 1) as i64] {
            assert!(inspect(&item(&["public.jpeg", PHOTO_ID], Some(n))).is_none());
        }
        let mut s = item(&["public.jpeg", PHOTO_ID], None);
        s.items[0].data[0].uti = PHOTO_ID.into();
        assert!(inspect(&s).is_none());
        s.items[0].data.clear();
        assert!(inspect(&s).is_none());
    }
    #[test]
    fn only_images() {
        for other in [
            "public.url",
            "public.file-url",
            "public.data",
            "public.utf8-plain-text",
            "org.nspasteboard.ConcealedType",
            "com.apple.flat-rtfd",
            "public.png",
            "com.adobe.pdf",
            "unknown",
        ] {
            assert!(inspect(&item(&["public.png", other], Some(100))).is_none())
        }
        for raw in [Format::Heic, Format::Heif, Format::Gif] {
            assert_eq!(
                inspect(&item(&["public.png", raw.uti()], None))
                    .unwrap()
                    .format,
                raw
            );
            assert!(inspect(&item(&[raw.uti(), "public.file-url"], None)).is_none());
        }
        let mut s = item(&["public.jpeg", "public.png"], Some(12));
        assert_eq!(inspect(&s).unwrap().format, Format::Png);
        s.items.push(s.items[0].clone());
        assert!(inspect(&s).is_none());
    }
    #[test]
    fn notes_only_known_pair_of_promises() {
        const R: &str = "com.apple.notes.richtext";
        for tags in [["public.png", R], [R, "public.png"]] {
            let mut s = item(&tags, None);
            let png = inspect(&s).unwrap();
            assert_eq!(png.format, Format::NotesPng);
            assert_eq!(png.format.uti(), "public.png");
            assert!(png.size.is_none());
            s.items[0].data[0].payload = Payload::Inline(vec![1]);
            assert!(inspect(&s).is_none());
            assert!(image_from(s, png).is_none());
        }
        for tags in [
            &[R][..],
            &[R, "public.jpeg"],
            &[R, "public.png", "public.file-url"],
            &[R, "public.png", "org.nspasteboard.ConcealedType"],
            &[R, "public.png", "public.utf8-plain-text"],
            &[R, "public.png", R],
            &[R, "public.png", "com.adobe.pdf"],
        ] {
            assert!(inspect(&item(tags, None)).is_none())
        }
        for size in [0, 1, -1] {
            assert!(inspect(&item(&[R, "public.png"], Some(size))).is_none())
        }
        let mut s = item(&[R, "public.png"], None);
        s.items[0].data.remove(0);
        assert!(inspect(&s).is_none());
    }
    #[test]
    fn bounds_and_revisions() {
        for size in [Some(-1), Some(MAX_WIRE as i64 + 1)] {
            assert!(inspect(&item(&["public.png"], size)).is_none())
        }
        let mut s = item(&["public.png"], Some(3));
        let offer = inspect(&s).unwrap();
        assert!(image_from(s.clone(), offer).is_none());
        s.items[0].data[0].payload = Payload::Inline(vec![1, 2, 3]);
        assert_eq!(image_from(s.clone(), offer).unwrap().as_slice(), &[1, 2, 3]);
        assert!(
            image_from(
                s.clone(),
                Offer {
                    revision: 9,
                    ..offer
                }
            )
            .is_none()
        );
        assert!(
            image_from(
                s,
                Offer {
                    size: Some(6),
                    ..offer
                }
            )
            .is_none()
        );
        assert_eq!(inspect(&item(&["public.jpeg"], None)).unwrap().size, None);
    }
}
