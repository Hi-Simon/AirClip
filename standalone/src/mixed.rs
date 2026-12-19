// SPDX-License-Identifier: GPL-2.0-only
//! 将手机分别声明的文字和图片按原条目顺序组装为 HTML。
//! 等待粘贴时只有表示描述，纯文本粘贴不请求任何图片。
use crate::{
    document::MAX_ITEMS,
    endpoint::Connected,
    markup, media,
    pixels::Bytes,
    resource,
    rich::{self, Choice, Target},
    wire,
};
use idevice::core_device::{GENERAL_PASTEBOARD, PasteboardPayload as Payload, PasteboardSnapshot};
use std::hash::{DefaultHasher, Hash, Hasher};

struct Piece {
    text: Option<rich::Offer>,
    image: Option<media::Offer>,
}
pub struct Composition {
    pub offer: rich::Offer,
    pieces: Vec<Piece>,
}
fn picture(t: &str) -> bool {
    matches!(
        t,
        "public.png"
            | "public.jpeg"
            | "com.compuserve.gif"
            | "public.heic"
            | "public.heif"
            | "public.image"
            | "public.tiff"
    )
}
pub fn inspect(snapshot: &PasteboardSnapshot) -> Option<Composition> {
    let revision = snapshot.change_count.filter(|n| *n >= 0)?;
    let items = &snapshot.items;
    if items.is_empty()
        || items.len() > MAX_ITEMS
        || snapshot
            .pasteboard_name
            .as_deref()
            .is_some_and(|p| p != GENERAL_PASTEBOARD)
        || !items.iter().any(|v| v.types.iter().any(|s| picture(s)))
        || !items.iter().any(|v| {
            v.types.iter().any(|s| {
                matches!(
                    s.as_str(),
                    rich::UTF8
                        | rich::HTML
                        | rich::RTF
                        | "public.utf16-plain-text"
                        | "public.utf16-external-plain-text"
                        | "public.plain-text"
                        | "public.text"
                )
            })
        })
    {
        return None;
    }
    let mut pieces = Vec::new();
    pieces.try_reserve_exact(items.len()).ok()?;
    let mut fingerprint = DefaultHasher::new();
    let (mut any_text, mut any_image) = (false, false);
    for (i, row) in items.iter().enumerate() {
        if row.index != i
            || row.types.is_empty()
            || row.types.len() > 16
            || row.types.len() != row.data.len()
            || row
                .types
                .iter()
                .enumerate()
                .any(|(j, t)| t.len() > 256 || row.types[..j].contains(t))
        {
            return None;
        }
        i.hash(&mut fingerprint);
        for (j, d) in row.data.iter().enumerate() {
            if !row.types.contains(&d.uti) || row.data[..j].iter().any(|e| d.uti == e.uti) {
                return None;
            }
            let Payload::Promised { size } = d.payload else {
                return None;
            };
            if size.is_some_and(|s| s < 0 || s as u64 > resource::DATA as u64) {
                return None;
            }
        }
        // 只对已检查过的承诺描述做浅层分流，绝不克隆内联私密内容。
        for ty in &row.types {
            ty.hash(&mut fingerprint);
            let Payload::Promised { size } = row.data.iter().find(|d| d.uti == *ty)?.payload else {
                return None;
            };
            size.hash(&mut fingerprint);
        }
        let view = |image: bool| {
            let mut item = row.clone();
            item.index = 0;
            item.types.retain(|s| picture(s) == image);
            item.data.retain(|e| picture(&e.uti) == image);
            PasteboardSnapshot {
                change_count: Some(revision),
                pasteboard_name: None,
                items: vec![item],
            }
        };
        let image = if row.types.iter().any(|t| picture(t)) {
            Some(media::inspect(&view(true))?)
        } else {
            None
        };
        let only_notes = image.is_some()
            && row
                .types
                .iter()
                .all(|t| picture(t) || t == "com.apple.notes.richtext");
        let text = if !only_notes && row.types.iter().any(|t| !picture(t)) {
            Some(rich::inspect(&view(false))?)
        } else {
            None
        };
        if text.is_none() && image.is_none() {
            return None;
        }
        any_text |= text.is_some();
        any_image |= image.is_some();
        pieces.push(Piece { text, image });
    }
    (any_text && any_image).then(|| Composition {
        offer: rich::Offer::composite(revision, fingerprint.finish()),
        pieces,
    })
}

fn extend(buf: &mut Bytes, b: &[u8]) -> Option<()> {
    if buf.len().checked_add(b.len())? > resource::DATA || !resource::available(b.len()) {
        return None;
    }
    buf.try_reserve(b.len()).ok()?;
    buf.extend_from_slice(b);
    Some(())
}
impl Piece {
    fn choice(&self, target: Target) -> Option<Choice> {
        let text = self.text?;
        text.choice(target).or_else(|| text.choice(Target::Plain))
    }
}
fn append_text(buf: &mut Bytes, target: Target, c: Choice, data: Bytes) -> Option<bool> {
    let prepared = rich::prepare(c, data)?;
    let html = target == Target::Html;
    let part = if html && c.target == Target::Plain {
        markup::fallback(std::str::from_utf8(&prepared).ok()?, true)?
    } else {
        prepared
    };
    if !buf.is_empty() {
        extend(buf, if html { b"<br>" } else { b"\r\n" })?;
    }
    extend(buf, &part)?;
    Some(html && part.windows(5).any(|w| w == b"<img "))
}
impl Composition {
    pub async fn render(
        &self,
        session: &mut Connected,
        c: Choice,
        live: impl Fn() -> bool,
    ) -> Option<Bytes> {
        if self.offer != c.offer || !live() || c.target == Target::Rtf {
            return None;
        }
        let mut buf = Bytes::default();
        for (index, piece) in self.pieces.iter().enumerate() {
            let mut embedded = false;
            if let Some(text) = piece.choice(c.target) {
                let source = text.source;
                let data = wire::load(session, index, source.uti, source.size, &live).await?;
                if !live() {
                    return None;
                }
                embedded = append_text(&mut buf, c.target, text, data)?;
            }
            if c.target == Target::Html
                && !embedded
                && let Some(image) = piece.image
            {
                let bytes =
                    wire::load(session, index, image.format.uti(), image.size, &live).await?;
                if !live() {
                    return None;
                }
                markup::append_image(&mut buf, image.format, &bytes)?;
            }
        }
        (live() && !buf.is_empty()).then_some(buf)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use idevice::core_device::{PasteboardEntry, PasteboardItem};
    fn many(groups: &[&[&str]]) -> PasteboardSnapshot {
        PasteboardSnapshot {
            change_count: Some(7),
            pasteboard_name: None,
            items: groups
                .iter()
                .enumerate()
                .map(|(index, types)| PasteboardItem {
                    index,
                    types: types.iter().map(|s| s.to_string()).collect(),
                    data: types
                        .iter()
                        .map(|s| PasteboardEntry {
                            uti: s.to_string(),
                            payload: Payload::Promised { size: None },
                        })
                        .collect(),
                })
                .collect(),
        }
    }
    #[test]
    fn private_metadata_never_becomes_a_resource() {
        for bad in [
            "public.file-url",
            "org.nspasteboard.ConcealedType",
            "unknown",
            "public.data",
            "com.apple.notes.unexpected",
        ] {
            assert!(inspect(&many(&[&[rich::HTML], &["public.png", bad]])).is_none());
            assert!(inspect(&many(&[&[rich::HTML, "public.png", bad]])).is_none());
        }
        let both = inspect(&many(&[&[rich::UTF8, rich::HTML, "public.jpeg"]])).unwrap();
        assert!(both.pieces[0].image.is_some() && both.pieces[0].choice(Target::Plain).is_some());
        assert_ne!(
            both.offer,
            inspect(&many(&[&[rich::UTF8, rich::HTML, "public.png"]]))
                .unwrap()
                .offer
        );
    }
    #[test]
    fn paste_text_without_fetching_pixels_or_compose_html_in_order() {
        let c = inspect(&many(&[
            &[rich::UTF8],
            &["com.compuserve.gif"],
            &[rich::HTML],
        ]))
        .unwrap();
        assert!(c.offer.delay());
        assert!(c.pieces[1].choice(Target::Plain).is_none());
        let gif=b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0\x3b";
        for target in [Target::Plain, Target::Html] {
            let mut buf = Bytes::default();
            append_text(
                &mut buf,
                target,
                c.pieces[0].choice(target).unwrap(),
                Bytes::new("开头<".as_bytes().to_vec()),
            )
            .unwrap();
            if target == Target::Html {
                markup::append_image(&mut buf, c.pieces[1].image.unwrap().format, gif).unwrap();
            }
            append_text(
                &mut buf,
                target,
                c.pieces[2].choice(target).unwrap(),
                Bytes::new("<b>结尾</b>".as_bytes().to_vec()),
            )
            .unwrap();
            let data = std::str::from_utf8(&buf).unwrap();
            if target == Target::Plain {
                assert_eq!(data, "开头<\r\n结尾");
            } else {
                assert!(data.starts_with("<pre>开头&lt;</pre><img src=\"data:image/gif;base64,"));
                assert!(data.ends_with("<br><b>结尾</b>"));
            }
        }
    }
}
