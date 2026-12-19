// SPDX-License-Identifier: GPL-2.0-only
//! 仅重建允许的格式。绝不转发 CF_HTML 的选区外文本、SourceURL、对象、脚本或资源引用。
use crate::{
    pixels::Bytes,
    resource::{DATA, available},
};
#[path = "markup/rtf.rs"]
mod rtf;
pub use rtf::{html_rtf, plain_rtf, rtf};

struct Buf(Bytes);
impl Buf {
    fn new() -> Self {
        Self(Bytes::new(Vec::new()))
    }
    fn add(&mut self, s: &str) -> Option<()> {
        let n = self.0.len().checked_add(s.len())?;
        if n > DATA {
            return None;
        }
        if n > self.0.capacity() {
            let cap = n.max(self.0.capacity().saturating_mul(2)).clamp(128, DATA);
            if !available(cap) {
                return None;
            }
            let extra = cap - self.0.len();
            self.0.try_reserve_exact(extra).ok()?;
        }
        self.0.extend_from_slice(s.as_bytes());
        Some(())
    }
    fn finish(self) -> Option<Bytes> {
        (!self.0.is_empty()).then_some(self.0)
    }
}
pub fn fallback(s: &str, html: bool) -> Option<Bytes> {
    if s.is_empty() || s.contains('\0') {
        return None;
    }
    let mut out = Buf::new();
    if html {
        out.add("<pre>")?;
        for c in s.chars() {
            match c {
                '<' => out.add("&lt;")?,
                '>' => out.add("&gt;")?,
                '&' => out.add("&amp;")?,
                _ => out.add(c.encode_utf8(&mut [0; 4]))?,
            }
        }
        out.add("</pre>")?
    } else {
        out.add("{\\rtf1\\ansi\\uc1 ")?;
        let mut cr = false;
        for u in s.encode_utf16() {
            match u {
                10 if cr => (),
                10 | 13 => out.add("\\par ")?,
                9 => out.add("\\tab ")?,
                32..=126 => {
                    if matches!(u, 92 | 123 | 125) {
                        out.add("\\")?
                    }
                    out.add((u as u8 as char).encode_utf8(&mut [0; 4]))?
                }
                _ => out.add(&format!("\\u{}?", u as i16))?,
            }
            cr = u == 13;
        }
        out.add("}")?
    }
    out.finish()
}
// public.html 没有 CF_HTML 的编码头。一些粘贴目标按本地单字节编码解释裸片段。
// 仅封装已重建的可见选区，Unicode 标量按 HTML 字符引用输出，代理对合并为一个引用。
// 长度在申请内存前精确计算。超出协议/提交预算时继续使用带编码声明的 UTF-8。
pub fn for_phone(fragment: Bytes) -> Option<Bytes> {
    // 只指定图片的行内布局，保留用户有意加入的换行和段落。目标应用仍可重排附件。
    let start: &[u8] = if fragment.windows(5).any(|w| w == b"<img ") {
        b"<html><head><meta charset=\"utf-8\"><style>img{display:inline;vertical-align:middle;max-width:100%;height:auto}</style></head><body>"
    } else {
        b"<html><head><meta charset=\"utf-8\"></head><body>"
    };
    const END: &[u8] = b"</body></html>";
    let original = std::str::from_utf8(&fragment).ok()?;
    if original.is_empty() || original.contains('\0') {
        return None;
    }
    let overhead = start.len() + END.len();
    let digits = |c: char| ((u32::BITS - (c as u32).leading_zeros()).div_ceil(4)) as usize;
    let expanded = original.chars().try_fold(overhead, |n, c| {
        n.checked_add(if c.is_ascii() { 1 } else { 4 + digits(c) })
    })?;
    let ascii = expanded <= DATA && available(expanded);
    let mut value = Bytes::new(Vec::new());
    let n = if ascii {
        expanded
    } else {
        fragment.len().checked_add(overhead)?
    };
    if n > DATA || (!ascii && !available(n)) {
        return None;
    }
    value.try_reserve_exact(n).ok()?;
    value.extend_from_slice(start);
    if ascii && expanded != fragment.len() + overhead {
        let mut start = 0;
        for (i, c) in original.char_indices() {
            if c.is_ascii() {
                continue;
            }
            value.extend_from_slice(&fragment[start..i]);
            value.extend_from_slice(b"&#x");
            for shift in (0..digits(c)).rev() {
                value.push(b"0123456789ABCDEF"[((c as usize) >> (4 * shift)) & 15]);
            }
            value.push(b';');
            start = i + c.len_utf8();
        }
        value.extend_from_slice(&fragment[start..]);
    } else {
        value.extend_from_slice(&fragment)
    }
    value.extend_from_slice(END);
    debug_assert_eq!(value.len(), n);
    Some(value)
}
fn payload(input: &[u8]) -> Option<&[u8]> {
    let end = input.iter().position(|b| *b == 0).unwrap_or(input.len());
    if end == 0 || end > DATA {
        return None;
    }
    Some(&input[..end])
}
fn selected_fragment(bytes: &[u8]) -> Option<(&[u8], bool)> {
    let all = std::str::from_utf8(payload(bytes)?).ok()?;
    // 无 HTML 上下文时正文可以直接以普通文字开头，不能用第一个 '<' 作为头部边界。
    let first = |name: &str| {
        all.split(['\r', '\n'])
            .take_while(|l| !l.starts_with('<'))
            .find_map(|l| l.strip_prefix(name))?
            .trim()
            .parse::<i64>()
            .ok()
    };
    let bound = match first("StartHTML:")? {
        -1 => first("StartFragment:")?,
        n => n,
    };
    let head = all.get(..usize::try_from(bound).ok()?)?;
    if !head.starts_with("Version:") || !head.ends_with(['\r', '\n']) {
        return None;
    }
    let offset = |name: &str| {
        let mut fields = head
            .split(['\r', '\n'])
            .filter_map(|l| l.strip_prefix(name));
        let val = fields.next()?.trim().parse::<i64>().ok()?;
        fields.next().is_none().then_some(val)
    };
    let a = usize::try_from(offset("StartFragment:")?).ok()?;
    let b = usize::try_from(offset("EndFragment:")?).ok()?;
    let lo = offset("StartHTML:")?;
    let hi = offset("EndHTML:")?;
    if a >= b
        || a < head.len()
        || (lo != -1 || hi != -1)
            && (usize::try_from(lo).ok()? > a
                || usize::try_from(hi).ok()? < b
                || hi as usize > all.len())
    {
        return None;
    }
    // 一些编辑器的渲染片段比真正选区宽。若提供选区，就不能把片段上下文发给另一端。
    let original = (a, b);
    let (a, b) = if head
        .split(['\r', '\n'])
        .any(|l| l.starts_with("StartSelection:") || l.starts_with("EndSelection:"))
    {
        match (offset("StartSelection:")?, offset("EndSelection:")?) {
            (-1, -1) => (a, b),
            (x, y) if x >= a as i64 && x < y && y <= b as i64 => (x as usize, y as usize),
            _ => return None,
        }
    } else {
        (a, b)
    };
    Some((all.get(a..b)?.as_bytes(), original == (a, b)))
}
pub fn from_windows(bytes: &[u8]) -> Option<Bytes> {
    html(selected_fragment(bytes)?.0, false)
}
pub fn from_windows_paired(
    bytes: &[u8],
    mut image: impl FnMut() -> Option<(crate::media::Format, Bytes)>,
) -> Option<Bytes> {
    let (part, full) = selected_fragment(bytes)?;
    // 必须是完整选区并只有一处图片槽。绝不将整段选区的位图误插到更小的选区。
    if !full
        || part
            .windows(4)
            .filter(|v| v.eq_ignore_ascii_case(b"<img"))
            .take(2)
            .count()
            != 1
    {
        return html(part, false);
    }
    rebuild(part, false, &mut image, None)
}
pub fn to_windows(fragment: &[u8]) -> Option<Bytes> {
    const BEGIN: &str = "<html><head><meta charset=\"utf-8\"></head><body><!--StartFragment-->";
    const END: &str = "<!--EndFragment--></body></html>";
    let header = |a, b, c, d| {
        format!(
            "Version:1.0\r\nStartHTML:{a:010}\r\nEndHTML:{b:010}\r\nStartFragment:{c:010}\r\nEndFragment:{d:010}\r\n"
        )
    };
    let n = header(0usize, 0usize, 0usize, 0usize).len();
    let start = n + BEGIN.len();
    let end = start.checked_add(fragment.len())?;
    let total = end.checked_add(END.len())?;
    let mut data = Buf::new();
    data.add(&header(n, total, start, end))?;
    data.add(BEGIN)?;
    data.add(std::str::from_utf8(fragment).ok()?)?;
    data.add(END)?;
    data.add("\0")?;
    data.finish()
}
fn style(out: &mut Buf, value: &str) -> Option<()> {
    // 只保留可见排版。去掉 url、@import、表达式、转义、任意属性及应用私有 CSS。
    let mut open = false;
    for attr in value.split(';') {
        let Some((key, val)) = attr.split_once(':') else {
            continue;
        };
        let (k, v) = (key.trim(), val.trim());
        if !matches!(
            k,
            "color"
                | "background-color"
                | "font-weight"
                | "font-style"
                | "font-size"
                | "font-family"
                | "text-decoration"
                | "text-align"
                | "vertical-align"
                | "white-space"
                | "line-height"
                | "border"
                | "padding"
        ) || v.is_empty()
            || !v
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b" #-.,%".contains(&c))
                && !(v.starts_with("rgb(") || v.starts_with("rgba("))
        {
            continue;
        }
        if v.contains('(')
            && !v
                .trim_start_matches("rgba")
                .trim_start_matches("rgb")
                .bytes()
                .all(|b| b"0123456789 ().,%".contains(&b))
        {
            continue;
        }
        if !open {
            out.add(" style=\"")?;
            open = true
        }
        out.add(k)?;
        out.add(":")?;
        out.add(v)?;
        out.add(";")?;
    }
    if open {
        out.add("\"")?
    }
    Some(())
}
// Cocoa HTML Writer 把样式写在 head 中，正文用 span.s1 / p.p1 引用。
// 只把这两种精确的类选择器按现有白名单转成行内样式，不保留原样式表或资源引用。
type Rules<'a> = std::collections::BTreeMap<(&'a str, &'a str), &'a str>;
fn read_styles<'a>(head: &'a str, rules: &mut Rules<'a>) -> Option<()> {
    let mut rest = head;
    while let Some(at) = rest.find("<style") {
        let start = rest[at..].find('>')? + at + 1;
        let (sheet, tail) = rest[start..].split_once("</style>")?;
        rest = tail;
        for row in sheet.split('}') {
            let Some((selector, body)) = row.split_once('{') else {
                continue;
            };
            if hidden(body) {
                return None;
            }
            let Some((tag, class)) = selector.trim().split_once('.') else {
                continue;
            };
            if !matches!(
                (tag, class.as_bytes().first()),
                ("p", Some(b'p')) | ("span", Some(b's'))
            ) || !(2..=10).contains(&class.len())
                || !class.as_bytes()[1..].iter().all(u8::is_ascii_digit)
            {
                continue;
            }
            if rules.len() >= 1024 || body.len() > 4096 {
                continue;
            }
            rules.insert((tag, class), body);
        }
    }
    Some(())
}
fn hidden(s: &str) -> bool {
    s.split(';').any(|rule| {
        let Some((k, v)) = rule.split_once(':') else {
            return false;
        };
        let name = k.trim();
        let val = v
            .trim()
            .split(['!', ' ', '\t', '\r', '\n'])
            .next()
            .unwrap_or("");
        (name.eq_ignore_ascii_case("display") && val.eq_ignore_ascii_case("none"))
            || (name.eq_ignore_ascii_case("visibility")
                && (val.eq_ignore_ascii_case("hidden") || val.eq_ignore_ascii_case("collapse")))
            || (name.eq_ignore_ascii_case("mso-hide") && val.eq_ignore_ascii_case("all"))
    })
}
fn attrs(out: &mut Buf, tag: &str, mut s: &str, rules: &Rules<'_>) -> Option<()> {
    let mut by_class = None;
    let mut link = false;
    let mut styled = false;
    while !s.trim_start().is_empty() {
        s = s.trim_start();
        if s == "/" {
            break;
        }
        let stop = s
            .find(|c: char| c == '=' || c.is_whitespace())
            .unwrap_or(s.len());
        if stop == 0 {
            return None;
        }
        let key = &s[..stop];
        s = s[stop..].trim_start();
        if !s.starts_with('=') {
            continue;
        }
        s = s[1..].trim_start();
        let value;
        if s.starts_with(['\'', '"']) {
            let i = 1 + s[1..].find(s.as_bytes()[0] as char)?;
            value = &s[1..i];
            s = &s[i + 1..];
        } else {
            let end = s.find(char::is_whitespace).unwrap_or(s.len());
            value = &s[..end];
            s = &s[end..];
        }
        if key.eq_ignore_ascii_case("style") && !styled {
            if hidden(value) {
                return None;
            }
            style(out, value)?;
            styled = true;
        } else if key.eq_ignore_ascii_case("class") && !rules.is_empty() {
            by_class = rules.get(&(tag, value)).copied();
        } else if tag == "a"
            && key.eq_ignore_ascii_case("href")
            && !link
            && (value.starts_with("https://") || value.starts_with("http://"))
            && value
                .bytes()
                .all(|c| c > 32 && !b"\"'<>\\\x7f".contains(&c))
        {
            out.add(" href=\"")?;
            out.add(value)?;
            out.add("\"")?;
            link = true;
        } else if matches!(key, "colspan" | "rowspan") && value.parse::<u16>().is_ok() {
            out.add(" ")?;
            out.add(key)?;
            out.add("=\"")?;
            out.add(value)?;
            out.add("\"")?;
        }
    }
    if !styled && let Some(css) = by_class {
        style(out, css)?;
    }
    Some(())
}
fn plain_part(out: &mut Buf, mut s: &str) -> Option<()> {
    while let Some(i) = s.find('&') {
        out.add(&s[..i])?;
        s = &s[i + 1..];
        let Some(n) = s.as_bytes().iter().take(16).position(|b| *b == b';') else {
            out.add("&")?;
            continue;
        };
        let token = &s[..n];
        let ch = match token {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "nbsp" => Some(' '),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => token
                .strip_prefix("#x")
                .and_then(|v| u32::from_str_radix(v, 16).ok())
                .or_else(|| token.strip_prefix('#')?.parse().ok())
                .and_then(char::from_u32),
        };
        if let Some(c) = ch.filter(|c| *c != '\0') {
            out.add(c.encode_utf8(&mut [0; 4]))?;
            s = &s[n + 1..];
        } else {
            out.add("&")?;
        }
    }
    out.add(s)
}
// 只重建选区内实际携带的位图。完全不访问 URL、文件、对象、CSS 资源或浏览器缓存。
fn data_source(mut attrs: &str) -> Option<&str> {
    let mut src = None;
    loop {
        attrs = attrs.trim_start();
        if attrs.is_empty() || attrs == "/" {
            return src;
        }
        let end = attrs
            .find(|c: char| c == '=' || c.is_ascii_whitespace())
            .unwrap_or(attrs.len());
        if end == 0 {
            return None;
        }
        let key = &attrs[..end];
        attrs = attrs[end..].trim_start();
        if key.eq_ignore_ascii_case("hidden") {
            return None;
        }
        let Some(rest) = attrs.strip_prefix('=') else {
            continue;
        };
        attrs = rest.trim_start();
        let value;
        if attrs.starts_with(['\'', '"']) {
            let e = 1 + attrs[1..].find(attrs.as_bytes()[0] as char)?;
            value = &attrs[1..e];
            attrs = &attrs[e + 1..];
        } else {
            let end = attrs.find(char::is_whitespace).unwrap_or(attrs.len());
            value = &attrs[..end];
            attrs = &attrs[end..];
        }
        if key.eq_ignore_ascii_case("src") {
            if src.replace(value).is_some() {
                return None;
            }
        } else if key.eq_ignore_ascii_case("style") && hidden(value) {
            return None;
        }
    }
}
fn checked_data(attrs: &str) -> Option<(&'static str, &str)> {
    use crate::pixels::{Codec, encoded_length};
    use base64::{Engine, engine::general_purpose::STANDARD};
    let (ty, src) = data_source(attrs)?.split_once(',')?;
    let (mime, codec) = [
        ("data:image/png;base64", Codec::Png),
        ("data:image/jpeg;base64", Codec::Jpeg),
        ("data:image/gif;base64", Codec::Gif),
        ("data:image/heic;base64", Codec::Heif),
        ("data:image/heif;base64", Codec::Heif),
    ]
    .into_iter()
    .find(|(mime, _)| ty.eq_ignore_ascii_case(mime))?;
    if src.is_empty() || !src.len().is_multiple_of(4) || src.len() > DATA {
        return None;
    }
    let mut bytes = crate::resource::allocate(src.len() / 4 * 3)?;
    let n = STANDARD.decode_slice(src, &mut bytes).ok()?;
    (encoded_length(&bytes[..n], codec)? == n).then_some((mime, src))
}
// 将独立像素条目附加到选区。只在目标要求 HTML 时运行，不重复编码现有内嵌图片。
pub(crate) fn append_image(
    html: &mut Bytes,
    format: crate::media::Format,
    bytes: &[u8],
) -> Option<()> {
    use crate::media::Format;
    use base64::{Engine, engine::general_purpose::STANDARD};
    let mime = match format {
        Format::Png | Format::NotesPng => "png",
        Format::Jpeg => "jpeg",
        Format::Gif => "gif",
        Format::Heic => "heic",
        Format::Heif => "heif",
    };
    let n = crate::pixels::encoded_length(bytes, format.codec())?;
    if n != bytes.len() {
        return None;
    }
    let start = format!("<img src=\"data:image/{mime};base64,");
    let size = n.div_ceil(3).checked_mul(4)?;
    let extra = start.len().checked_add(size + 2)?;
    if html.len().checked_add(extra)? > DATA || !available(extra) {
        return None;
    }
    html.try_reserve_exact(extra).ok()?;
    html.extend_from_slice(start.as_bytes());
    let at = html.len();
    html.resize(at + size, 0);
    if STANDARD.encode_slice(bytes, &mut html[at..]).ok()? != size {
        return None;
    }
    html.extend_from_slice(b"\">");
    Some(())
}
pub fn html(raw: &[u8], plain: bool) -> Option<Bytes> {
    rebuild(raw, plain, || None, None)
}
// 字节位置以净化后的片段为准，地址只借用原表示。在普通 HTML、纯文本等路径上不收集。
pub(crate) const MAX_IMAGE_SLOTS: usize = 1024;
pub(crate) fn local_id(url: &str) -> bool {
    let Some(path) = url
        .strip_prefix("file:///")
        .or_else(|| url.strip_prefix("file://localhost/"))
    else {
        return false;
    };
    url.len() <= 8192
        && path.bytes().all(|b| b.is_ascii_graphic())
        && !path.contains(['\\', '?', '#', '"', '\'', '<', '>'])
        && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

pub(crate) type ImageSlot<'a> = (usize, &'a str);
pub(crate) fn notes_html<'a>(raw: &'a [u8], slots: &mut Vec<ImageSlot<'a>>) -> Option<Bytes> {
    slots.clear();
    rebuild(raw, false, || None, Some(slots))
}
fn rebuild<'a>(
    raw: &'a [u8],
    plain: bool,
    mut attached: impl FnMut() -> Option<(crate::media::Format, Bytes)>,
    mut slots: Option<&mut Vec<ImageSlot<'a>>>,
) -> Option<Bytes> {
    let mut s = std::str::from_utf8(raw)
        .ok()?
        .trim_start_matches('\u{feff}')
        .trim_end_matches('\0');
    if s.contains('\0') {
        return None;
    }
    let mut out = Buf::new();
    let mut rules = Rules::new();
    let mut pending_break = false;
    while !s.is_empty() {
        if !s.starts_with('<') {
            let i = s.find('<').unwrap_or(s.len());
            let part = &s[..i];
            s = &s[i..];
            if plain {
                if pending_break && !out.0.is_empty() {
                    out.add("\r\n")?
                }
                pending_break = false;
                plain_part(&mut out, part)?;
            } else {
                out.add(part)?
            }
            continue;
        }
        if s.starts_with("<!--") {
            s = &s[s.find("-->")? + 3..];
            continue;
        }
        let end = s.find('>')?;
        let t = s.get(1..end)?.trim();
        s = &s[end + 1..];
        if t.contains('<') {
            return None;
        }
        let close = t.starts_with('/');
        let t = t.strip_prefix('/').unwrap_or(t).trim_start();
        let n = t
            .find(|c: char| c == '/' || c.is_whitespace())
            .unwrap_or(t.len());
        if n == 0 || n > 64 {
            continue;
        }
        let name = t[..n].to_ascii_lowercase();
        let tag = name.as_str();
        if matches!(
            tag,
            "head" | "script" | "style" | "title" | "iframe" | "object" | "svg" | "template"
        ) && !close
        {
            let closing = format!("</{tag}>");
            let idx = s
                .as_bytes()
                .windows(closing.len())
                .position(|b| b.eq_ignore_ascii_case(closing.as_bytes()))?;
            if tag == "head" {
                read_styles(&s[..idx], &mut rules)?;
            }
            s = &s[idx + closing.len()..];
            continue;
        }
        if tag == "img" {
            if !close
                && !plain
                && let Some((mime, src)) = checked_data(&t[n..])
            {
                out.add("<img src=\"")?;
                out.add(mime)?;
                out.add(",")?;
                out.add(src)?;
                out.add("\">")?;
            } else if !close
                && !plain
                && data_source(&t[n..])
                    .is_some_and(|s| s.starts_with("cid:") || s.starts_with("blob:"))
                && let Some((format, raw)) = attached()
            {
                // 忽略 CID/Blob 的地址，只取本次系统剪贴板已经公开的独立图片。
                append_image(&mut out.0, format, &raw)?;
            } else if !close
                && let Some(ref mut list) = slots
                && let Some(src) = data_source(&t[n..])
                && local_id(src)
            {
                if list.len() >= MAX_IMAGE_SLOTS {
                    // 位置太多只保留安全文本，不能只还原前一部分。
                    list.clear();
                    slots = None;
                } else {
                    list.push((out.0.len(), src));
                }
            }
            continue;
        }
        // 丢弃带隐藏内容的表示，不能靠去掉隐藏样式把它变成可见正文。
        if !close && n < t.len() {
            let attrs = t[n..].to_ascii_lowercase();
            let compact = attrs.split_ascii_whitespace().collect::<String>();
            if attrs
                .split_ascii_whitespace()
                .any(|a| a == "hidden" || a.starts_with("hidden="))
                || [
                    "display:none",
                    "visibility:hidden",
                    "mso-hide:all",
                    "visibility:collapse",
                ]
                .iter()
                .any(|v| compact.contains(v))
            {
                return None;
            }
        }
        if !matches!(
            tag,
            "p" | "div"
                | "br"
                | "hr"
                | "b"
                | "strong"
                | "i"
                | "em"
                | "s"
                | "del"
                | "strike"
                | "u"
                | "a"
                | "sup"
                | "sub"
                | "small"
                | "span"
                | "mark"
                | "pre"
                | "code"
                | "blockquote"
                | "ul"
                | "ol"
                | "li"
                | "table"
                | "thead"
                | "tbody"
                | "tfoot"
                | "tr"
                | "td"
                | "th"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
        ) {
            continue;
        }
        if plain {
            if tag == "br" {
                out.add("\r\n")?
            } else if close
                && matches!(
                    tag,
                    "p" | "div" | "tr" | "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
                )
            {
                pending_break = true
            } else if close && matches!(tag, "td" | "th") {
                out.add("\t")?
            }
        } else {
            out.add(if close { "</" } else { "<" })?;
            out.add(tag)?;
            if !close {
                attrs(&mut out, tag, &t[n..], &rules)?
            }
            out.add(">")?;
        }
    }
    out.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cocoa_style_is_rebuilt_without_stylesheet_or_source() {
        let raw = r#"<html><head><style type="text/css">
        p.p1 {font-size: 15px; color: rgb(1, 2, 3)}
        span.s1 {font-family: 'UICTFontTextStyleBody'; font-weight: bold; background: url(https://invalid.invalid)}
        span.s2 {font-style: italic; text-decoration: underline}
        </style></head><body><p class="p1"><span class="s1">苹果 96</span><span class="s2">🍏</span></p></body></html>"#;
        let data = html(raw.as_bytes(), false).unwrap();
        let s = std::str::from_utf8(&data).unwrap();
        assert!(
            s.contains("font-weight:bold;")
                && s.contains("font-style:italic;")
                && s.contains("color:rgb(1, 2, 3);")
        );
        assert!(!s.contains("url(") && !s.contains("class=") && !s.contains("<style"));
        assert_eq!(
            html(raw.as_bytes(), true).unwrap().as_slice(),
            "苹果 96🍏".as_bytes()
        );
        assert!(
            html(
                raw.replace("font-weight: bold", "display: none !important")
                    .as_bytes(),
                false
            )
            .is_none()
        );
    }
    #[test]
    fn phone_html_is_self_describing_and_safe_with_a_single_byte_reader() {
        let input = "<b>粗体 90</b>　<i>斜体 91</i>　<u>下划线 92</u><br>蓝色中文　🍏　A &amp; B　&lt;结束&gt;";
        let data =
            for_phone(from_windows(&to_windows(input.as_bytes()).unwrap()).unwrap()).unwrap();
        assert!(data.is_ascii());
        let ascii = std::str::from_utf8(&data).unwrap();
        assert!(ascii.contains("charset=\"utf-8\""));
        assert!(ascii.contains("&#x1F34F;"));
        assert!(ascii.contains("<b>") && ascii.contains("</b>"));
        assert!(!ascii.contains("StartFragment"));
        assert_eq!(
            html(&data, true).unwrap(),
            html(input.as_bytes(), true).unwrap()
        );
        let s = "🌈 & <script> \u{10ffff} é";
        let rescued = for_phone(fallback(s, true).unwrap()).unwrap();
        assert!(rescued.is_ascii());
        assert_eq!(&*html(&rescued, true).unwrap(), s.as_bytes());
    }

    #[test]
    fn rebuild_unusable_format_from_visible_text_only() {
        let text = "中文🍎\r\n<iframe>\\{} \t&";
        let h = fallback(text, true).unwrap();
        assert!(!h.windows(7).any(|b| b == b"<iframe"));
        assert_eq!(&*html(&h, true).unwrap(), text.as_bytes());
        assert_eq!(
            &*plain_rtf(fallback(text, false).unwrap()).unwrap(),
            text.as_bytes()
        )
    }
    #[test]
    fn utf8_offsets_and_no_surrounding_context() {
        let expected = "<p><b>中文🍎</b><br> &amp; 字母</p>";
        let win = to_windows(expected.as_bytes()).unwrap();
        let data = from_windows(&win).unwrap();
        assert_eq!(&*data, expected.as_bytes());
        assert_eq!(&*html(&data, true).unwrap(), "中文🍎\r\n & 字母".as_bytes());
        let mut broken = win.clone();
        broken[23] = b'X';
        assert!(from_windows(&broken).is_none());
        let mut broken = win;
        let p = broken
            .windows(14)
            .position(|s| s == b"StartFragment:")
            .unwrap();
        broken[p + 14..p + 24].fill(b'0');
        assert!(from_windows(&broken).is_none());
    }
    #[test]
    fn respect_smaller_selection_and_hidden_text() {
        let fragment = "不要发送<em>已选择🍏</em>不要发送";
        let selected = "<em>已选择🍏</em>";
        let prefix = |a, b, x, y| {
            format!(
                "Version:1.0\r\nStartHTML:-1\r\nEndHTML:-1\r\nStartFragment:{a:010}\r\nEndFragment:{b:010}\r\nStartSelection:{x:010}\r\nEndSelection:{y:010}\r\n"
            )
        };
        let start = prefix(0usize, 0usize, 0usize, 0usize).len();
        let pos = start + fragment.find('<').unwrap();
        let doc = |x, y| prefix(start, start + fragment.len(), x, y) + fragment;
        assert_eq!(
            &*from_windows(doc(pos, pos + selected.len()).as_bytes()).unwrap(),
            selected.as_bytes()
        );
        assert!(from_windows(doc(1, pos).as_bytes()).is_none());
        for h in [
            "<p hidden>x</p>",
            "<div style='DISPLAY : none'>x</div>",
            "<span style='visibility:hidden'>x</span>",
        ] {
            assert!(html(h.as_bytes(), false).is_none());
        }
    }
    #[test]
    fn embedded_picture_round_trip_keeps_order_and_excludes_external_content() {
        let gif=b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0\x3b";
        let mut mixed = Bytes::new("<b>苹果</b>".as_bytes().to_vec());
        append_image(&mut mixed, crate::media::Format::Gif, gif).unwrap();
        mixed.extend_from_slice(b"end");
        let clean = html(&mixed, false).unwrap();
        assert_eq!(clean, mixed);
        assert_eq!(html(&mixed, true).unwrap().as_slice(), "苹果end".as_bytes());
        assert_eq!(from_windows(&to_windows(&mixed).unwrap()).unwrap(), mixed);
        let mobile = for_phone(mixed).unwrap();
        let view = std::str::from_utf8(&mobile).unwrap();
        assert!(
            view.contains("<img src=\"data:image/gif;base64,")
                && view.ends_with("end</body></html>")
        );
        let cid = to_windows(b"front<img src='cid:private'>back").unwrap();
        let result = from_windows_paired(&cid, || {
            Some((crate::media::Format::Gif, Bytes::new(gif.to_vec())))
        })
        .unwrap();
        let s = std::str::from_utf8(&result).unwrap();
        assert!(
            s.starts_with("front<img src=\"data:image/gif;base64,")
                && s.ends_with("back")
                && !s.contains("private")
        );
        let many = to_windows(b"A<img src='cid:abc'><img src='cid:def'>B").unwrap();
        assert_eq!(
            from_windows_paired(&many, || panic!("不猜测多图顺序"))
                .unwrap()
                .as_slice(),
            b"AB"
        );
        for bad in [
            "https://hidden/path",
            "file:///C:/private",
            "data:image/svg+xml;base64,PHN2Zz4=",
            "data:image/png;base64,AAAA",
            "data:image/gif;base64,SGVsbG8=",
        ] {
            let input = format!("A<img onload='alert(1)' src='{bad}'>B");
            assert_eq!(html(input.as_bytes(), false).unwrap().as_slice(), b"AB");
        }
    }
    #[test]
    fn portable_sample_retains_both_images_in_order() {
        let sample = include_str!("../examples/content/图文混排.html");
        let body = sample
            .split_once("<div class=\"sample\">")
            .unwrap()
            .1
            .split_once("</div>")
            .unwrap()
            .0;
        let data = html(body.as_bytes(), false).unwrap();
        // 同一行图文在 CF_HTML 和手机表示之间不得增加硬换行或块级包装。
        let sent = for_phone(from_windows(&to_windows(body.as_bytes()).unwrap()).unwrap()).unwrap();
        let phone = std::str::from_utf8(&sent).unwrap();
        assert!(
            !phone.contains(['\n', '\r'])
                && !["<br", "<p>", "<div", "<pre"]
                    .iter()
                    .any(|tag| phone.contains(tag))
        );
        assert_eq!(phone.matches("<img ").count(), 2);
        assert!(phone.contains("img{display:inline;"));
        assert_eq!(
            html(&sent, true).unwrap().as_slice(),
            "开头 🍏中间结束".as_bytes()
        );
        let s = std::str::from_utf8(&data).unwrap();
        let pos = [
            "开头 🍏",
            "data:image/png;base64,",
            "中间",
            "data:image/gif;base64,",
            "结束",
        ]
        .map(|t| s.find(t).unwrap());
        assert!(pos.windows(2).all(|p| p[0] < p[1]));
        assert_eq!(
            html(&data, true).unwrap().as_slice(),
            "开头 🍏中间结束".as_bytes()
        );
        assert_eq!(data, from_windows(&to_windows(&data).unwrap()).unwrap());
        use base64::{Engine, engine::general_purpose::STANDARD};
        for (mime, codec) in [
            ("png", crate::pixels::Codec::Png),
            ("gif", crate::pixels::Codec::Gif),
        ] {
            let field = s
                .split_once(&format!("data:image/{mime};base64,"))
                .unwrap()
                .1
                .split('"')
                .next()
                .unwrap();
            let original = STANDARD.decode(field).unwrap();
            let decoder = crate::pixels::Decoder::with_codec(&original, codec).unwrap();
            let mut dib = vec![0; decoder.len];
            assert_eq!(dib.len(), 124 + 96 * 56 * 4);
            decoder.render(&mut dib).unwrap();
        }
    }
    #[test]
    fn keep_table_and_links_exclude_active_content() {
        let input = r#"<HTML><head><style>PRIVATE</style></head><body><table><tr><td style="color:#468; background:url(x);font-weight:bold" onclick="PRIVATE">A</td></tr></table><a href='https://example.org/a'>Link</a><img src="file:///PRIVATE"><a href="javascript:PRIVATE">X</a><!--PRIVATE--><script>PRIVATE</script></body></HTML>"#;
        let a = html(input.as_bytes(), false).unwrap();
        let s = std::str::from_utf8(&a).unwrap();
        assert_eq!(
            s,
            r#"<table><tr><td style="color:#468;font-weight:bold;">A</td></tr></table><a href="https://example.org/a">Link</a><a>X</a>"#
        );
        assert!(html(b"<a href=\"unterminated>", false).is_none());
    }
}
