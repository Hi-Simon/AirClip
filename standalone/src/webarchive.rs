// SPDX-License-Identifier: GPL-2.0-only
//! 只从同一条备忘录选区的 WebSubresources 取图片。绝不访问地址、加载网页或解析私有笔记。
//! 只走固定层数，数据借用原缓冲，避免将整个归档递归反序列化、展开重复引用。
use crate::{
    markup::{self, ImageSlot, MAX_IMAGE_SLOTS, local_id},
    media::Format,
    pixels::Bytes,
    resource::{DATA, available},
};
use std::collections::BTreeMap;

fn number(raw: &[u8]) -> Option<usize> {
    let mut buf = [0u8; size_of::<usize>()];
    let pos = buf.len().checked_sub(raw.len())?;
    buf[pos..].copy_from_slice(raw);
    Some(usize::from_be_bytes(buf))
}

struct Archive<'a> {
    data: &'a [u8],
    table: &'a [u8],
    offset: usize,
    reference: usize,
    root: usize,
}
impl<'a> Archive<'a> {
    fn open(bytes: &'a [u8]) -> Option<Self> {
        if !bytes.starts_with(b"bplist00") || bytes.len() > DATA {
            return None;
        }
        let (body, trailer) = bytes.split_at_checked(bytes.len().checked_sub(32)?)?;
        let offset = trailer[6] as usize;
        let reference = trailer[7] as usize;
        if !(1..=8).contains(&offset) || !(1..=8).contains(&reference) {
            return None;
        }
        let count = number(&trailer[8..16])?;
        let root = number(&trailer[16..24])?;
        let (data, table) = body.split_at_checked(number(&trailer[24..])?)?;
        (root < count && table.len() == count.checked_mul(offset)? && data.len() >= 9).then_some(
            Self {
                data,
                table,
                offset,
                reference,
                root,
            },
        )
    }
    // 只接受调用方指定的标量或容器。读取容器时返回索引区，绝不跟随未请求的引用。
    fn object(&self, id: usize, kind: u8, unit: usize) -> Option<&'a [u8]> {
        let entry = self
            .table
            .get(id.checked_mul(self.offset)?..)?
            .get(..self.offset)?;
        let at = number(entry)?;
        if at < 8 {
            return None;
        }
        let (&tag, mut payload) = self.data.get(at..)?.split_first()?;
        if tag >> 4 != kind {
            return None;
        }
        let mut len = (tag & 15) as usize;
        if len == 15 {
            let (&size, next) = payload.split_first()?;
            if !(0x10..=0x13).contains(&size) {
                return None;
            }
            let (integer, rest) = next.split_at_checked(1 << (size & 15))?;
            len = number(integer)?;
            payload = rest;
        }
        payload.get(..len.checked_mul(unit)?)
    }
    fn ascii(&self, id: usize, max: usize) -> Option<&'a str> {
        let bytes = self.object(id, 5, 1)?;
        (bytes.len() <= max && bytes.is_ascii()).then(|| std::str::from_utf8(bytes).ok())?
    }
    // 外层 None 表示结构异常，内层 None 表示条目合法且未声明该字段。
    fn lookup(&self, object: usize, key: &str) -> Option<Option<usize>> {
        let dict = self.object(object, 13, 2 * self.reference)?;
        let (keys, values) = dict.split_at(dict.len() / 2);
        if keys.len() > 32 * self.reference {
            return None;
        }
        let mut matched = None;
        for (k, v) in keys
            .chunks_exact(self.reference)
            .zip(values.chunks_exact(self.reference))
        {
            if self.ascii(number(k)?, 128)? == key && matched.replace(number(v)?).is_some() {
                return None;
            }
        }
        Some(matched)
    }
    fn field(&self, object: usize, key: &str) -> Option<usize> {
        self.lookup(object, key)?
    }
    fn resources(&self) -> Option<BTreeMap<&'a str, usize>> {
        let list = self.object(
            self.field(self.root, "WebSubresources")?,
            10,
            self.reference,
        )?;
        if list.is_empty() || list.len() > MAX_IMAGE_SLOTS * self.reference {
            return None;
        }
        let mut by_url = BTreeMap::new();
        for entry in list.chunks_exact(self.reference) {
            let id = number(entry)?;
            let name = self.ascii(self.field(id, "WebResourceURL")?, 8192)?;
            if local_id(name) && by_url.insert(name, id).is_some() {
                return None;
            }
        }
        Some(by_url)
    }
    fn content(&self, id: usize) -> Option<(&'a str, &'a [u8])> {
        // WebKit 仅在有类型时才写入 MIME。缺省值不覆盖已声明但无效或重复的字段。
        let mime = match self.lookup(id, "WebResourceMIMEType")? {
            Some(value) => self.ascii(value, 128)?,
            None => "",
        };
        let bytes = self.object(self.field(id, "WebResourceData")?, 4, 1)?;
        Some((mime, bytes))
    }
}

fn image(mime: &str, bytes: &[u8]) -> Option<Format> {
    use Format::*;
    let format = match mime {
        "image/png" => Png,
        "image/jpeg" => Jpeg,
        "image/gif" => Gif,
        "image/heic" => Heic,
        "image/heif" => Heif,
        "" => {
            // 无类型时仅接受本轮实测的两种容器。按数据结构判定，不依赖扩展名。
            return [Png, Gif]
                .into_iter()
                .find(|f| crate::pixels::encoded_length(bytes, f.codec()) == Some(bytes.len()));
        }
        "application/octet-stream" => {
            return [Png, Gif, Jpeg, Heif]
                .into_iter()
                .find(|f| crate::pixels::encoded_length(bytes, f.codec()) == Some(bytes.len()));
        }
        _ => return None,
    };
    Some(format)
}

// 先核对地址的唯一对应、累计长度与顺序，再一次预留最终输出。拒绝重复索引放大。
// 任何一个槽不匹配就回退到净化文本，不按资源的出现顺序猜测。
fn weave(
    clean: &[u8],
    slots: &[ImageSlot<'_>],
    archive: &Archive<'_>,
    resources: &BTreeMap<&str, usize>,
) -> Option<Bytes> {
    let mut parts = Vec::with_capacity(slots.len());
    let mut source_len = 0usize;
    let mut total = clean.len();
    let mut start = 0;
    for &(at, url) in slots {
        let id = *resources.get(url)?;
        let (mime, bytes) = archive.content(id)?;
        source_len = source_len.checked_add(bytes.len())?;
        if bytes.is_empty() || source_len > archive.data.len() {
            return None;
        }
        total = total.checked_add(36 + bytes.len().div_ceil(3).checked_mul(4)?)?;
        if total > DATA {
            return None;
        }
        parts.push((clean.get(start..at)?, image(mime, bytes)?, bytes));
        start = at;
    }
    if !available(total) {
        return None;
    }
    let mut result = Bytes::default();
    result.try_reserve_exact(total).ok()?;
    for (text, format, bytes) in parts {
        result.extend_from_slice(text);
        markup::append_image(&mut result, format, bytes)?;
    }
    result.extend_from_slice(clean.get(start..)?);
    Some(result)
}

pub(crate) fn compose(clean: &[u8], slots: &[ImageSlot<'_>], bytes: &[u8]) -> Option<Bytes> {
    if slots.is_empty() || slots.len() > MAX_IMAGE_SLOTS {
        return None;
    }
    let archive = Archive::open(bytes)?;
    let resources = archive.resources()?;
    if slots.iter().all(|(_, url)| resources.contains_key(*url)) {
        return weave(clean, slots, &archive, &resources);
    }
    // 不同表示有时分配不同临时地址。仅当归档主页净化后逐字节相同，且图位完全一致，
    // 才能按主页自身的引用查询。主页正文从不交付，也不按文件名或扩展名匹配。
    if slots.iter().any(|(_, url)| resources.contains_key(*url)) {
        return None;
    }
    let (mime, page) = archive.content(archive.field(archive.root, "WebMainResource")?)?;
    if mime != "text/html" {
        return None;
    }
    let mut alternate = Vec::new();
    let checked = markup::notes_html(page, &mut alternate)?;
    if checked.as_slice() != clean || !slots.iter().map(|s| s.0).eq(alternate.iter().map(|s| s.0)) {
        return None;
    }
    drop(checked);
    weave(clean, &alternate, &archive, &resources)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use plist::{Dictionary, Value};
    const BLUE: &str = "file:///tmp/notes/1.png";
    const GREEN: &str = "file:///tmp/notes/2.gif";
    fn bytes(mime: &str) -> Vec<u8> {
        let sample = include_str!("../examples/content/图文混排.html");
        let data = sample
            .split_once(&format!("data:image/{mime};base64,"))
            .unwrap()
            .1
            .split('"')
            .next()
            .unwrap();
        STANDARD.decode(data).unwrap()
    }
    fn resource(url: &str, mime: &str, data: Vec<u8>) -> Value {
        let mut object = Dictionary::new();
        object.insert("WebResourceURL".into(), url.into());
        object.insert("WebResourceMIMEType".into(), mime.into());
        object.insert("WebResourceData".into(), Value::Data(data));
        // 内部二进制响应完全无须解包。
        object.insert(
            "WebResourceResponse".into(),
            Value::Data(b"bplist00".to_vec()),
        );
        Value::Dictionary(object)
    }
    fn bundle(page: &str, resources: Vec<Value>) -> Vec<u8> {
        let mut root = Dictionary::new();
        root.insert("WebSubresources".into(), Value::Array(resources));
        root.insert(
            "WebMainResource".into(),
            resource("about:blank", "text/html", page.as_bytes().to_vec()),
        );
        let mut result = vec![];
        Value::Dictionary(root)
            .to_writer_binary(&mut result)
            .unwrap();
        result
    }
    fn images() -> Vec<Value> {
        vec![
            resource(GREEN, "image/gif", bytes("gif")),
            resource(
                "https://example.invalid/no",
                "text/html",
                b"PRIVATE".to_vec(),
            ),
            resource(BLUE, "image/png", bytes("png")),
        ]
    }
    fn sample() -> String {
        format!(
            "<html><body><span>开头 🍏</span><img src=\"{BLUE}\"><b>中间</b><img src='{GREEN}'/>结束</body></html>"
        )
    }
    fn render(content: &str, b: &[u8]) -> Option<Bytes> {
        let mut list = vec![];
        let clean = markup::notes_html(content.as_bytes(), &mut list)?;
        compose(&clean, &list, b)
    }
    #[test]
    fn notes_inline_images_follow_sanitized_slots_and_survive_repeat_paste() {
        let input = sample();
        let b = bundle(&input, images());
        let mut expected = Bytes::new("<span>开头 🍏</span>".as_bytes().to_vec());
        markup::append_image(&mut expected, Format::Png, &bytes("png")).unwrap();
        expected.extend_from_slice("<b>中间</b>".as_bytes());
        markup::append_image(&mut expected, Format::Gif, &bytes("gif")).unwrap();
        expected.extend_from_slice("结束".as_bytes());
        for _ in 0..2 {
            let output = render(&input, &b).unwrap();
            assert_eq!(output, expected);
            let native = markup::to_windows(&output).unwrap();
            assert_eq!(markup::from_windows(&native).unwrap(), expected);
            let raw = std::str::from_utf8(&native).unwrap();
            assert!(!raw.contains("file:") && !raw.contains("PRIVATE") && !raw.contains("https:"));
        }
    }
    #[test]
    fn no_external_files_hidden_slots_or_ordinary_html() {
        for path in [
            "file://server/x",
            "file:////server/share",
            "file:///../test",
            "file:///x\\y",
            "file:///notes?q",
            "file:///notes#anchor",
            "https://a/",
            "cid:x",
            "blob:y",
            "data:text/plain,x",
        ] {
            assert!(!local_id(path));
        }
        for attrs in ["hidden", "style='display: none'", "src='file:///oops'"] {
            let mut list = vec![];
            let input = format!("A<img {attrs} src='{BLUE}'>B");
            assert_eq!(
                markup::notes_html(input.as_bytes(), &mut list)
                    .unwrap()
                    .as_slice(),
                b"AB"
            );
            assert!(list.is_empty());
        }
        let marker = format!("A<img src='{BLUE}'>B");
        assert_eq!(
            markup::html(marker.as_bytes(), false).unwrap().as_slice(),
            b"AB"
        );
        assert_eq!(
            markup::html(marker.as_bytes(), true).unwrap().as_slice(),
            b"AB"
        );
        let mut list = vec![];
        let large = marker.repeat(MAX_IMAGE_SLOTS + 1);
        assert_eq!(
            markup::notes_html(large.as_bytes(), &mut list)
                .unwrap()
                .len(),
            (MAX_IMAGE_SLOTS + 1) * 2
        );
        assert!(list.is_empty());
    }
    #[test]
    fn archive_main_requires_identical_clean_text_styles_and_slots() {
        let input = sample().replace("tmp/notes/", "tmp/other/");
        let result = render(&input, &bundle(&sample(), images())).unwrap();
        assert_eq!(result, render(&sample(), &bundle("", images())).unwrap());
        for altered in [
            sample().replace("中间", "改动"),
            sample().replace("<b>", "<i>"),
            sample().replace(
                &format!("<img src='{GREEN}'/>结束"),
                &format!("结束<img src='{GREEN}'/>"),
            ),
            sample().replace(GREEN, "file:///unknown/2.gif"),
        ] {
            assert!(render(&input, &bundle(&altered, images())).is_none());
        }
        assert!(
            render(
                &sample().replace(BLUE, "file:///other/1.png"),
                &bundle(&sample(), images())
            )
            .is_none()
        );
    }
    #[test]
    fn reject_wrong_mime_ambiguous_duplicate_truncated_or_missing_attachment() {
        let input = sample();
        let mut entries = images();
        entries.pop();
        assert!(render(&input, &bundle(&input, entries.clone())).is_none());
        for replacement in [
            resource(BLUE, "image/gif", bytes("png")),
            resource(BLUE, "text/html", bytes("png")),
            resource(BLUE, "image/png", b"fake".to_vec()),
            resource(
                BLUE,
                "image/png",
                [bytes("png"), b"trailer".to_vec()].concat(),
            ),
            resource("file:///other/1.png", "image/png", bytes("png")),
        ] {
            let mut wrong = entries.clone();
            wrong.push(replacement);
            assert!(render(&input, &bundle(&input, wrong)).is_none());
        }
        let mut same = images();
        same.push(resource(BLUE, "image/png", bytes("png")));
        assert!(render(&input, &bundle(&input, same)).is_none());
    }
    #[test]
    fn missing_type_allows_only_intact_png_and_gif_without_guessing_names() {
        let mut entries = images();
        for id in [0, 2] {
            entries[id]
                .as_dictionary_mut()
                .unwrap()
                .remove("WebResourceMIMEType");
        }
        let input = sample();
        assert_eq!(
            render(&input, &bundle("", entries.clone())).unwrap(),
            render(&input, &bundle("", images())).unwrap()
        );
        let mut bad = entries.clone();
        bad[2]
            .as_dictionary_mut()
            .unwrap()
            .insert("WebResourceMIMEType".into(), Value::Boolean(false));
        assert!(render(&input, &bundle("", bad)).is_none());
        for raw in [
            b"fake".to_vec(),
            vec![0xff, 0xd8, 0xff, 0xff, 0xd9],
            bytes("gif")[..12].to_vec(),
        ] {
            entries[0]
                .as_dictionary_mut()
                .unwrap()
                .insert("WebResourceData".into(), Value::Data(raw));
            assert!(render(&input, &bundle("", entries.clone())).is_none());
        }
    }
    #[test]
    fn bounded_plist_offsets_lengths_and_references() {
        let data = bundle("", images());
        let input = sample();
        let mut slots = vec![];
        let clean = markup::notes_html(input.as_bytes(), &mut slots).unwrap();
        for end in 0..data.len() {
            assert!(compose(&clean, &slots, &data[..end]).is_none());
        }
        let mut corrupt = data.clone();
        for i in 0..data.len() {
            corrupt[i] ^= 0xff;
            let _ = compose(&clean, &slots, &corrupt);
            corrupt[i] ^= 0xff;
        }
        let mut invalid = data.clone();
        invalid[8..18].fill(255);
        invalid[8] = 0xdf;
        invalid[9] = 0x13;
        assert!(compose(&clean, &slots, &invalid).is_none());
        let pos = invalid.len() - 32;
        invalid[pos..].fill(255);
        assert!(compose(&clean, &slots, &invalid).is_none());
    }
}
