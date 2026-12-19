// SPDX-License-Identifier: GPL-2.0-only
//! 公开文本表示。对混合私有标记默认拒绝，仅允许为备忘录可见图位匹配同项网页归档。
use crate::{pixels::Bytes, resource::DATA};
use idevice::core_device::{GENERAL_PASTEBOARD, PasteboardPayload as Payload, PasteboardSnapshot};
use zeroize::Zeroizing;

pub const UTF8: &str = "public.utf8-plain-text";
pub const HTML: &str = "public.html";
pub const RTF: &str = "public.rtf";
const PLACES: [&str; 6] = [
    UTF8,
    "public.plain-text",
    "public.text",
    "public.utf16-external-plain-text",
    "public.utf16-plain-text",
    "public.utf8-tab-separated-values-text",
];

pub struct Text {
    pub plain: Zeroizing<String>,
    pub html: Option<Bytes>,
    pub rtf: Option<Bytes>,
}
impl Text {
    pub fn parts(&self) -> impl Iterator<Item = (&'static str, &[u8])> {
        [
            (HTML, self.html.as_deref().map(Vec::as_slice)),
            (RTF, self.rtf.as_deref().map(Vec::as_slice)),
            (UTF8, Some(self.plain.as_bytes())),
        ]
        .into_iter()
        .filter_map(|(uti, v)| v.map(|b| (uti, b)))
    }
}

// 原版 NPP 只有在本次 clipboard-read 获批后才进入。拒绝不等、空、意外截断。
// .NET 对截在代理对中间的最后一个字符进行 U+FFFD 替换。
pub fn matches_broker(reply: &str, full: &str) -> bool {
    if reply.is_empty() || full.is_empty() {
        return false;
    }
    if reply == full {
        return true;
    }
    let mut expected = full.encode_utf16();
    let mut actual = reply.encode_utf16();
    for i in 0..65536 {
        let (Some(a), Some(b)) = (actual.next(), expected.next()) else {
            return false;
        };
        if a != b && !(i == 65535 && a == 0xfffd && (0xd800..=0xdbff).contains(&b)) {
            return false;
        }
    }
    actual.next().is_none() && expected.next().is_some()
}

#[derive(Clone, Copy, Eq, PartialEq, Debug)]
pub enum Target {
    Plain,
    Html,
    Rtf,
}
pub const TARGETS: [Target; 3] = [Target::Plain, Target::Html, Target::Rtf];
#[derive(Clone, Copy, Eq, PartialEq, Debug)]
pub struct Representation {
    pub uti: &'static str,
    pub size: Option<usize>,
}
#[derive(Clone, Copy, Eq, PartialEq, Debug)]
pub struct Offer {
    pub revision: i64,
    plain: Option<Representation>,
    html: Option<Representation>,
    rtf: Option<Representation>,
    archive: Option<Representation>,
    extra: bool,
    composition: Option<u64>,
}
#[derive(Clone, Copy, Eq, PartialEq, Debug)]
pub struct Choice {
    pub offer: Offer,
    pub target: Target,
    pub source: Representation,
}
impl Choice {
    // 仅目标真正索取 HTML 时才允许再次核对同一代的内嵌资源。
    pub fn archive(self) -> Option<Representation> {
        if self.target == Target::Html && self.source.uti == HTML {
            self.offer.archive
        } else {
            None
        }
    }
}
impl Offer {
    pub fn composite(revision: i64, key: u64) -> Self {
        Self {
            revision,
            plain: Some(Representation {
                uti: UTF8,
                size: None,
            }),
            html: Some(Representation {
                uti: HTML,
                size: None,
            }),
            rtf: None,
            archive: None,
            extra: true,
            composition: Some(key),
        }
    }
    pub fn choice(self, target: Target) -> Option<Choice> {
        let source = match target {
            Target::Plain => self.plain.or(self.html).or(self.rtf),
            Target::Html => self.html.or(self.rtf),
            Target::Rtf => self.rtf,
        }?;
        Some(Choice {
            offer: self,
            target,
            source,
        })
    }
    pub fn delay(self) -> bool {
        // 直接内嵌的小型纯文本沿用已验证的低延迟通道。其余只登记格式。
        self.extra
            || self.html.is_some()
            || self.rtf.is_some()
            || self.plain.is_none_or(|p| p.size.is_none_or(|n| n > 16384))
    }
}
pub fn inspect(s: &PasteboardSnapshot) -> Option<Offer> {
    let revision = s.change_count.filter(|n| *n >= 0)?;
    if s.pasteboard_name
        .as_deref()
        .is_some_and(|name| name != GENERAL_PASTEBOARD)
    {
        return None;
    }
    let [item] = s.items.as_slice() else {
        return None;
    };
    if item.index != 0 || item.types.is_empty() || item.types.len() > 12 {
        return None;
    }
    let mut out = Offer {
        revision,
        plain: None,
        html: None,
        rtf: None,
        archive: None,
        extra: false,
        composition: None,
    };
    // 私有笔记、Markdown、RTFD、旧粘贴板别名均不取正文。网页归档须另行匹配。
    let notes = item.types.iter().any(|s| s.eq_ignore_ascii_case(NOTES));
    if item.data.len() > item.types.len()
        || item.data.iter().enumerate().any(|(i, d)| {
            !item.types.contains(&d.uti)
                || item.data[..i].iter().any(|x| x.uti == d.uti)
                || matches!(d.payload, Payload::Inline(_))
        })
    {
        return None;
    }
    let mut markdown = false;
    let mut preference = PLACES.len();
    for (index, t) in item.types.iter().enumerate() {
        if item.types[..index]
            .iter()
            .any(|other| t.eq_ignore_ascii_case(other))
        {
            return None;
        }
        let label = t.as_str();
        if sidecar(label, notes, &item.types) {
            markdown |= label == NOTES_MARKDOWN;
            out.extra = true;
            continue;
        }
        // 必须先明确这是允许的公开类型，才能忽略来源暂时没有提供的表示。
        let place = PLACES.iter().position(|p| t == p);
        if label != HTML && label != RTF && place.is_none() {
            return None;
        }
        let Some(Payload::Promised { size }) =
            item.data.iter().find(|d| d.uti == *t).map(|d| &d.payload)
        else {
            if !notes {
                return None;
            }
            out.extra = true;
            continue;
        };
        if size.is_some_and(|n| n < 0 || n as u64 > DATA as u64) {
            return None;
        }
        if *size == Some(0) {
            // 空表示不能替代一项实际内容，允许同一条目中另一种公开格式接管。
            out.extra = true;
            continue;
        }
        let size = size.map(|v| v as usize);
        match label {
            HTML => out.html = Some(Representation { uti: HTML, size }),
            RTF => out.rtf = Some(Representation { uti: RTF, size }),
            _ => {
                let pos = place?;
                out.extra |= pos >= 3 || size.is_none_or(|n| n > 16384);
                if pos < preference {
                    preference = pos;
                    out.plain = Some(Representation {
                        uti: PLACES[pos],
                        size,
                    })
                }
            }
        }
    }
    // 备忘录也会附带 Markdown。只接受可独立取用的公开纯文本或 HTML，
    // 不把 Markdown 作为正文，不因它放行空表示、仅 RTF 或异常长度。
    if markdown
        && ((out.plain.is_none() && out.html.is_none())
            || item.data.iter().any(|d| {
                matches!(d.payload, Payload::Promised { size: Some(n) } if n < 0 || n as u64 > DATA as u64)
            }))
    {
        return None;
    }
    if out.html.is_some()
        && item.types.iter().any(|s| s == NOTES)
        && let Some(Payload::Promised { size }) = item
            .data
            .iter()
            .find(|d| d.uti == WEB_ARCHIVE)
            .map(|d| &d.payload)
        && size.is_none_or(|n| n > 0 && n as u64 <= DATA as u64)
    {
        out.archive = Some(Representation {
            uti: WEB_ARCHIVE,
            size: size.map(|n| n as usize),
        });
    }
    out.choice(Target::Plain).map(|_| out)
}
const WEB_ARCHIVE: &str = "com.apple.webarchive";
const NOTES: &str = "com.apple.notes.richtext";
const NOTES_MARKDOWN: &str = "net.daringfireball.markdown";
// iOS 旧粘贴板标签也可能经 UTType 转成动态 UTI。只按完整标签相等判断，
// 不授权其它 dyn.*、文件承诺、私密标记、附件或 URL。绝不解析这些表示的内容。
// 分别对应 ?0=6:4= 和 ?0=7:4= 后接原标签。
const IOS_PASTE: &str =
    "dyn.ah62d4rv4gu80wx4xeb3gw25kebv085xyqz1hkkduqf31k3masbu1g7dfqm10c6xeeb4hw6df";
const IOS_PASTE_DATA: &str =
    "dyn.ah62d4r34gu80wx4xeb3gw25kebv085xyqz1hkkduqf31k3masbu1g7dfqm10c6xeeb4hw6df";
const WEB_PASTE: &str = "dyn.ah62d4rv4gu8yc6durvwwaz5fqkuec6xdrby1q3masbu1g7dfqm10c6xeeb4hw6df";
// 只利用公开记录的新旧格式对应关系，见 TEST-093.md。旧名称不能独立取得正文。
pub(crate) fn paired_alias(t: &str) -> Option<&'static str> {
    match t {
        "NSStringPboardType" => Some(UTF8),
        "Apple HTML pasteboard type" => Some(HTML),
        "NeXT Rich Text Format v1.0 pasteboard type" => Some(RTF),
        "NeXT RTFD pasteboard type" => Some("com.apple.flat-rtfd"),
        _ => None,
    }
}
fn sidecar(t: &str, notes: bool, types: &[String]) -> bool {
    if t == NOTES_MARKDOWN {
        return notes && types.iter().any(|s| s == NOTES);
    }
    if let Some(modern) = paired_alias(t) {
        return notes && types.iter().any(|tag| tag == modern);
    }
    // 仅忽略已知伴随格式的 ASCII 大小写差异。绝不改写实际向手机索取的类型。
    // 不做 trim、前缀、通配或相似匹配。动态类型仍然逐字节核对。
    t.eq_ignore_ascii_case(NOTES)
        || t.eq_ignore_ascii_case("com.apple.flat-rtfd")
        || (notes
            && (matches!(t, IOS_PASTE | IOS_PASTE_DATA | WEB_PASTE)
                || [
                    "iOS rich content paste pasteboard type",
                    WEB_ARCHIVE,
                    "com.apple.uikit.attributedstring",
                    "Apple Web Archive pasteboard type",
                    "com.apple.rtfd",
                ]
                .iter()
                .any(|known| t.eq_ignore_ascii_case(known))))
}

#[derive(Debug, PartialEq)]
pub struct Skipped {
    pub reason: &'static str,
    pub system_type: Option<String>,
}
impl Skipped {
    fn reason(reason: &'static str) -> Self {
        Self {
            reason,
            system_type: None,
        }
    }
}
fn system_format(t: &str) -> Option<String> {
    if paired_alias(t).is_some() {
        return Some(t.to_owned());
    }
    // 本机 UI 限制为 80 字符。只显示可辨认的系统格式标识；拒绝混入自由文字、URL 和长数字。
    if !(8..=52).contains(&t.len()) {
        return None;
    }
    let system = ["public.", "com.apple.", "org.webkit."]
        .iter()
        .any(|p| t.starts_with(p))
        && t.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_+".contains(&c))
        })
        && !t
            .as_bytes()
            .windows(5)
            .any(|w| w.iter().all(u8::is_ascii_digit));
    let legacy = ["iOS ", "Apple ", "WebKit "]
        .iter()
        .any(|p| t.starts_with(p))
        && t.ends_with(" pasteboard type")
        && t.bytes().all(|c| c.is_ascii_alphabetic() || c == b' ');
    (system || legacy).then(|| t.to_owned())
}
fn type_summary(t: &str, has: &impl Fn(&str) -> bool) -> String {
    if let Some(name) = system_format(t) {
        return name;
    }
    // 名称不适合显示时提供足以定位的类别与公开表示，仍然不请求任何数据。
    let group = if t.starts_with("dyn.") {
        "动态标识"
    } else if t.starts_with("org.nspasteboard.") {
        "隐私或来源标记"
    } else if t.contains(' ') {
        "旧式格式名"
    } else if t.contains('/') {
        "媒体类型"
    } else if !t.is_ascii() {
        "非 ASCII 标签"
    } else {
        "其他附属格式"
    };
    let mut labels = vec![];
    if PLACES.iter().any(|v| has(v)) {
        labels.push("文本");
    }
    if has(HTML) {
        labels.push("HTML");
    }
    if has(RTF) {
        labels.push("RTF");
    }
    format!("{group} · 同时有{}", labels.join("、"))
}
// 只用于拒绝说明。不得因此对未通过检测的条目发起 RESOLVE。
pub fn skipped_note(s: &PasteboardSnapshot) -> Option<Skipped> {
    let [item] = s.items.as_slice() else {
        return None;
    };
    let has = |v: &str| item.types.iter().any(|t| t == v);
    if !item.types.iter().any(|t| t.eq_ignore_ascii_case(NOTES))
        || [
            "public.file-url",
            "com.adobe.pdf",
            "public.png",
            "public.jpeg",
        ]
        .iter()
        .any(|n| has(n))
    {
        return None;
    }
    // 在备忘录中单独复制 ZIP，实机会只公布这一个私有类型。
    // 它也能代表其他笔记对象。未见公开表示时既不猜文件类型，也不请求笔记正文。
    if item.index == 0 && matches!(item.types.as_slice(), [ty] if ty == NOTES) {
        return Some(Skipped::reason(
            "备忘录只提供了内部格式，已跳过。可在备忘录中直接共享附件。",
        ));
    }
    if !(has(HTML) || has(RTF) || PLACES.iter().any(|v| has(v))) {
        return Some(Skipped::reason("备忘录没有可单独提取的公开文字"));
    }
    if item.types.len() > 12 || item.index != 0 {
        return Some(Skipped::reason("备忘录格式数量或索引异常 · 未读取文字"));
    }
    if let Some(t) = item.types.iter().find(|t| {
        !sidecar(t, true, &item.types)
            && !matches!(t.as_str(), HTML | RTF)
            && !PLACES.contains(&t.as_str())
    }) {
        let reason = if t.starts_with("dyn.") {
            "备忘录带有未知动态格式 · 未读取文字"
        } else if t.starts_with("org.nspasteboard.") {
            "备忘录带有隐私或来源标记 · 未读取文字"
        } else {
            "备忘录附有未支持的格式 · 未读取文字"
        };
        return Some(Skipped {
            reason,
            system_type: Some(type_summary(t, &has)),
        });
    }
    if item
        .data
        .iter()
        .any(|d| matches!(d.payload, Payload::Inline(_)))
    {
        return Some(Skipped::reason("备忘录含意外内嵌数据 · 未请求文字"));
    }
    if item.data.len() > item.types.len() || item.data.iter().any(|d| !has(&d.uti)) {
        return Some(Skipped::reason("备忘录的格式和数据列表不一致 · 未读取文字"));
    }
    if item
        .data
        .iter()
        .enumerate()
        .any(|(i, d)| item.data[..i].iter().any(|x| x.uti == d.uti))
        || item.types.iter().enumerate().any(|(i, t)| {
            item.types[..i]
                .iter()
                .any(|other| other.eq_ignore_ascii_case(t))
        })
    {
        return Some(Skipped::reason("备忘录包含重复的格式描述 · 未读取文字"));
    }
    if item
        .data
        .iter()
        .any(|d| matches!(d.payload,Payload::Promised{size:Some(n)} if n<0 || n as u64>DATA as u64))
    {
        return Some(Skipped::reason("备忘录的文字长度描述不合法 · 未读取文字"));
    }
    Some(Skipped::reason("备忘录没有可取的公开文字表示"))
}
fn utf8(uti: &str, mut bytes: Bytes) -> Option<Bytes> {
    if (uti == HTML && (bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff])))
        || matches!(
            uti,
            "public.utf16-plain-text" | "public.utf16-external-plain-text"
        )
    {
        let (data, be) = if bytes.starts_with(&[0xfe, 0xff]) {
            (&bytes[2..], true)
        } else if bytes.starts_with(&[0xff, 0xfe]) {
            (&bytes[2..], false)
        } else if uti == "public.utf16-plain-text" {
            (&bytes[..], false)
        } else {
            return None;
        };
        if data.len() % 2 != 0 {
            return None;
        }
        let chars = || {
            char::decode_utf16(data.as_chunks::<2>().0.iter().map(|p| {
                if be {
                    u16::from_be_bytes(*p)
                } else {
                    u16::from_le_bytes(*p)
                }
            }))
        };
        let len = chars().try_fold(0usize, |n, c| n.checked_add(c.ok()?.len_utf8()))?;
        let mut v = crate::resource::allocate(len)?;
        let mut at = 0;
        for c in chars() {
            at += c.ok()?.encode_utf8(&mut v[at..]).len()
        }
        bytes = v;
    }
    if uti == HTML && bytes.last() == Some(&0) {
        bytes.pop();
    }
    let s = std::str::from_utf8(&bytes).ok()?;
    (!s.is_empty() && s.len() <= DATA && !s.contains('\0')).then_some(bytes)
}
fn decoded(c: Choice, data: Bytes) -> Option<Bytes> {
    if data.is_empty() || c.source.size.is_some_and(|n| n != data.len()) {
        return None;
    }
    if c.source.uti == HTML {
        utf8(HTML, data)
    } else {
        Some(data)
    }
}
pub(crate) fn notes_html(c: Choice, data: Bytes) -> Option<Bytes> {
    c.archive()?;
    decoded(c, data)
}
// 对每个已登记格式仅在 Windows 实际取用时转换一次。
pub fn prepare(c: Choice, data: Bytes) -> Option<Bytes> {
    let data = decoded(c, data)?;
    match (c.target, c.source.uti) {
        (Target::Html, HTML) => crate::markup::html(&data, false),
        (Target::Rtf, RTF) => crate::markup::rtf(data),
        (Target::Html, RTF) => crate::markup::html_rtf(data),
        (Target::Plain, HTML) => crate::markup::html(&data, true),
        (Target::Plain, RTF) => crate::markup::plain_rtf(data),
        (Target::Plain, _) => utf8(c.source.uti, data),
        _ => None,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use idevice::core_device::{PasteboardEntry, PasteboardItem};
    fn sample(types: &[&str]) -> PasteboardSnapshot {
        PasteboardSnapshot {
            change_count: Some(5),
            pasteboard_name: Some("general".into()),
            items: vec![PasteboardItem {
                index: 0,
                types: types.iter().map(|x| x.to_string()).collect(),
                data: types
                    .iter()
                    .map(|x| PasteboardEntry {
                        uti: x.to_string(),
                        payload: Payload::Promised { size: None },
                    })
                    .collect(),
            }],
        }
    }
    #[test]
    fn approved_prefix_never_becomes_the_clipboard() {
        let a = "中".repeat(65535);
        let body = format!("{a}👩‍💻结尾");
        assert!(matches_broker(&format!("{a}�"), &body));
        assert!(!matches_broker(&a, &body));
        assert!(matches_broker(&"ab".repeat(32768), &"ab".repeat(80000)));
        assert!(!matches_broker("abc", "abcde") && !matches_broker("", &body));
    }
    #[test]
    fn notes_archive_must_be_explicit_paired_and_requested_as_html() {
        let mut phone = sample(&[
            NOTES,
            UTF8,
            HTML,
            WEB_ARCHIVE,
            NOTES_MARKDOWN,
            "com.apple.flat-rtfd",
        ]);
        let get = |s: &PasteboardSnapshot| inspect(s)?.choice(Target::Html)?.archive();
        let selected = inspect(&phone).unwrap();
        assert_eq!(get(&phone).unwrap().uti, WEB_ARCHIVE);
        assert!(selected.choice(Target::Plain).unwrap().archive().is_none());
        assert!(selected.choice(Target::Rtf).is_none());
        let a = selected.choice(Target::Html).unwrap();
        assert!(notes_html(a, Bytes::default()).is_none());
        assert_eq!(
            &*notes_html(a, Bytes::new(vec![255, 254, 65, 0])).unwrap(),
            b"A"
        );
        for n in [-1, 0, DATA as i64 + 1] {
            phone.items[0].data[3].payload = Payload::Promised { size: Some(n) };
            assert!(get(&phone).is_none());
        }
        phone.items[0].data.remove(3);
        assert!(get(&phone).is_none());
        for f in [
            vec![NOTES, UTF8, WEB_ARCHIVE],
            vec![NOTES, HTML, "COM.APPLE.WEBARCHIVE"],
            vec!["COM.APPLE.NOTES.RICHTEXT", HTML, WEB_ARCHIVE],
            vec![NOTES, HTML, "Apple Web Archive pasteboard type"],
            vec![NOTES, HTML, WEB_ARCHIVE, "public.file-url"],
            vec![NOTES, HTML, WEB_ARCHIVE, "org.nspasteboard.ConcealedType"],
            vec![NOTES, HTML, WEB_ARCHIVE, WEB_ARCHIVE],
            vec![HTML, WEB_ARCHIVE],
        ] {
            assert!(get(&sample(&f)).is_none());
        }
    }
    #[test]
    fn notes_markdown_never_becomes_a_source() {
        let md = "net.daringfireball.markdown";
        let mut phone = sample(&[
            UTF8,
            NOTES,
            "com.apple.webarchive",
            "com.apple.flat-rtfd",
            "iOS rich content paste pasteboard type",
            HTML,
            md,
        ]);
        let offer = inspect(&phone).expect("备忘录一项七种表示");
        assert!(offer.delay());
        assert_eq!(offer.choice(Target::Plain).unwrap().source.uti, UTF8);
        assert_eq!(offer.choice(Target::Html).unwrap().source.uti, HTML);
        assert!(offer.choice(Target::Rtf).is_none());
        // 只用公开格式。没有承诺 Markdown 内容也不影响选择。
        phone.items[0].data.pop();
        assert_eq!(inspect(&phone), Some(offer));
        phone.items[0].types.pop();
        assert_eq!(inspect(&phone), Some(offer));
        for public in [UTF8, HTML, "public.utf16-plain-text"] {
            let one = sample(&[md, public, NOTES]);
            let selected = inspect(&one).unwrap();
            assert_eq!(selected.choice(Target::Plain).unwrap().source.uti, public);
            assert!(selected.delay());
        }
    }

    #[test]
    fn markdown_is_only_an_exact_notes_sidecar_with_available_public_text() {
        let md = "net.daringfireball.markdown";
        for types in [
            &[md][..],
            &[UTF8, HTML, md],
            &[NOTES, md],
            &[NOTES, RTF, md],
            &[NOTES, UTF8, "net.daringfireball.markdown.private"],
            &[NOTES, UTF8, "net.daringfireball.Markdown"],
            &["COM.APPLE.NOTES.RICHTEXT", HTML, md],
            &[NOTES, HTML, md, md],
        ] {
            assert!(inspect(&sample(types)).is_none(), "{types:?}");
        }
        for label in [
            "unknown.private.test",
            "org.nspasteboard.ConcealedType",
            "org.nspasteboard.TransientType",
            "public.file-url",
            "public.png",
            "com.adobe.pdf",
            "public.url",
        ] {
            let s = sample(&[NOTES, UTF8, HTML, md, label]);
            assert!(inspect(&s).is_none(), "{label}");
        }
        let mut invalid = sample(&[NOTES, md, RTF, HTML]);
        invalid.items[0].data[3].payload = Payload::Promised { size: Some(0) };
        assert!(inspect(&invalid).is_none());
        invalid.items[0].data.pop();
        assert!(inspect(&invalid).is_none());
        let mut unsafe_item = sample(&[NOTES, UTF8, md]);
        unsafe_item.items[0].data[2].payload = Payload::Inline(vec![1]);
        assert!(inspect(&unsafe_item).is_none());
        unsafe_item.items[0].data[2].payload = Payload::Promised { size: Some(-1) };
        assert!(inspect(&unsafe_item).is_none());
    }

    #[test]
    fn notes_private_attachment_has_an_explanation_and_no_read_path() {
        let item = sample(&[NOTES]);
        assert!(inspect(&item).is_none());
        assert!(crate::mixed::inspect(&item).is_none());
        assert!(crate::media::inspect(&item).is_none());
        assert!(crate::document::batch(&item).is_none());
        let skip = skipped_note(&item).unwrap();
        assert!(skip.reason.contains("内部格式"));
        assert!(skip.system_type.is_none());
        assert!(!skip.reason.contains("ZIP"));
        let public = sample(&[NOTES, "public.zip-archive"]);
        assert_eq!(
            crate::document::batch(&public).unwrap().source(0),
            Some((0, "public.zip-archive"))
        );
    }
    #[test]
    fn notes_only_resolves_explicit_text_types() {
        assert_eq!(
            skipped_note(&sample(&["com.apple.notes.richtext", HTML, "x-private"])),
            Some(Skipped {
                reason: "备忘录附有未支持的格式 · 未读取文字",
                system_type: Some("其他附属格式 · 同时有HTML".to_owned())
            })
        );
        assert!(skipped_note(&sample(&["public.jpeg", "com.apple.notes.richtext"])).is_none());
        let mut item = sample(&[
            "com.apple.notes.richtext",
            "iOS rich content paste pasteboard type",
            "com.apple.flat-rtfd",
            HTML,
            "com.apple.webarchive",
            UTF8,
        ]);
        let text = inspect(&item).unwrap();
        assert!(text.delay());
        assert_eq!(text.choice(Target::Plain).unwrap().source.uti, UTF8);
        assert_eq!(text.choice(Target::Html).unwrap().source.uti, HTML);
        assert!(text.choice(Target::Rtf).is_none());
        item.items[0].data.remove(1);
        assert_eq!(inspect(&item), Some(text));
        item.items[0].types.push("unknown".into());
        assert!(inspect(&item).is_none());
        for forbidden in [
            "public.url",
            "public.file-url",
            "public.jpeg",
            "org.nspasteboard.ConcealedType",
            "x-private",
        ] {
            assert!(
                inspect(&sample(&[
                    "com.apple.notes.richtext",
                    UTF8,
                    HTML,
                    forbidden
                ]))
                .is_none()
            );
        }
        assert!(inspect(&sample(&["com.apple.webarchive", UTF8])).is_none());
        let mut dup = sample(&[HTML, RTF]);
        dup.items[0].data[1].uti = HTML.into();
        assert!(inspect(&dup).is_none());
    }
    #[test]
    fn notes_metadata_aliases_are_exact_and_never_resolved() {
        for alias in [IOS_PASTE, IOS_PASTE_DATA, WEB_PASTE, "com.apple.rtfd"] {
            let s = sample(&[NOTES, alias, UTF8, HTML]);
            let a = inspect(&s).unwrap();
            assert_eq!(a.choice(Target::Html).unwrap().source.uti, HTML);
            assert_eq!(a.choice(Target::Plain).unwrap().source.uti, UTF8);
            assert!(a.choice(Target::Rtf).is_none());
            assert!(inspect(&sample(&[alias, UTF8, HTML])).is_none());
        }
        for bad in [
            "x-private",
            "org.nspasteboard.ConcealedType",
            "public.file-url",
            "dyn.ah62d4rv4gu8y6y4usm1044pxqzb085xyqz1hk64uqm10c6xenv61a3k",
        ] {
            assert!(inspect(&sample(&[NOTES, UTF8, HTML, bad])).is_none());
        }
        for bad in [
            "com.acme.sensitive",
            "note",
            "public.a\nprivate",
            "public.https://example.com",
            "dyn.asdf",
            "org.nspasteboard.ConcealedType",
        ] {
            assert!(system_format(bad).is_none());
        }
        let s = sample(&[NOTES, "com.apple.unknown", UTF8, HTML]);
        assert_eq!(
            skipped_note(&s).unwrap().system_type.as_deref(),
            Some("com.apple.unknown")
        );
        assert!(inspect(&s).is_none());
    }
    #[test]
    fn notes_legacy_aliases_only_ignore_letter_case() {
        let marker = "com.apple.Notes.RichText";
        for label in [
            "ios rich content paste pasteboard type",
            "com.apple.WebArchive",
            "APPLE WEB ARCHIVE PASTEBOARD TYPE",
            "com.apple.RTFD",
        ] {
            let input = sample(&[marker, label, "com.apple.flat-RTFD", HTML, UTF8]);
            let a = inspect(&input).unwrap();
            assert!(a.delay());
            assert_eq!(a.choice(Target::Html).unwrap().source.uti, HTML);
            assert_eq!(a.choice(Target::Plain).unwrap().source.uti, UTF8);
            assert!(inspect(&sample(&[label, UTF8])).is_none());
        }
        for t in [
            "ios rich content paste pasteboard type ",
            "com.apple.WebArchive.other",
            "com.apple.webarchive\0",
            "org.nspasteboard.TransientType",
            "com.apple.pasteboard.promised-file-url",
            "public.file-url",
            "x-private",
        ] {
            assert!(inspect(&sample(&[marker, HTML, UTF8, t])).is_none());
        }
        let dup = sample(&[NOTES, marker, UTF8]);
        assert!(inspect(&dup).is_none());
        assert!(skipped_note(&dup).unwrap().reason.contains("重复"));
        assert!(inspect(&sample(&[NOTES, "com.apple.WebArchive"])).is_none());
    }
    #[test]
    fn note_old_names_require_the_matching_modern_type() {
        for (label, modern, other) in [
            ("NSStringPboardType", UTF8, HTML),
            ("Apple HTML pasteboard type", HTML, UTF8),
            ("NeXT Rich Text Format v1.0 pasteboard type", RTF, UTF8),
            ("NeXT RTFD pasteboard type", "com.apple.flat-rtfd", UTF8),
        ] {
            let note = sample(&[NOTES, label, other, modern]);
            let a = inspect(&note).expect("旧名称不应挡住对应的公开文字");
            assert!(a.delay());
            for target in TARGETS {
                if let Some(choice) = a.choice(target) {
                    assert!(matches!(choice.source.uti, UTF8 | HTML | RTF));
                }
            }
            assert!(inspect(&sample(&[label, other, modern])).is_none());
            let incomplete = sample(&[NOTES, label, other]);
            assert!(inspect(&incomplete).is_none());
            assert_eq!(
                skipped_note(&incomplete).unwrap().system_type.as_deref(),
                Some(label)
            );
            for bad in [
                "org.nspasteboard.ConcealedType",
                "CorePasteboardFlavorType 0x74657874",
                "NSFilenamesPboardType",
                "Apple URL pasteboard type",
                "com.apple.WebKit.custom-pasteboard-data",
            ] {
                assert!(inspect(&sample(&[NOTES, label, other, modern, bad])).is_none());
            }
        }
        let label = "com.apple.uikit.attributedstring";
        assert!(inspect(&sample(&[NOTES, label, HTML, UTF8])).is_some());
        assert!(inspect(&sample(&[label, HTML, UTF8])).is_none());
        assert!(inspect(&sample(&[NOTES, label])).is_none());
    }
    #[test]
    fn cocoa_html_bom_endianness_and_plain_text() {
        let a = inspect(&sample(&[NOTES, HTML])).unwrap();
        for be in [false, true] {
            let html = "<html><head><style>span.s1 {font-weight: bold}</style></head><body><span class=\"s1\">苹果 96🍏</span></body></html>";
            let bytes = Bytes::new(
                [0xfeff]
                    .into_iter()
                    .chain(html.encode_utf16())
                    .chain([0])
                    .flat_map(|p| if be { p.to_be_bytes() } else { p.to_le_bytes() })
                    .collect(),
            );
            let rich = prepare(a.choice(Target::Html).unwrap(), bytes.clone()).unwrap();
            assert!(
                std::str::from_utf8(&rich)
                    .unwrap()
                    .contains("font-weight:bold")
            );
            assert_eq!(
                prepare(a.choice(Target::Plain).unwrap(), bytes)
                    .unwrap()
                    .as_slice(),
                "苹果 96🍏".as_bytes()
            );
        }
        assert!(
            prepare(
                a.choice(Target::Html).unwrap(),
                Bytes::new(vec![255, 254, 0])
            )
            .is_none()
        );
    }
    #[test]
    fn omitted_or_empty_text_uses_another_public_flavor() {
        let mut s = sample(&[NOTES, UTF8, HTML]);
        s.items[0].data[1].payload = Payload::Promised { size: Some(0) };
        let a = inspect(&s).unwrap();
        assert_eq!(a.choice(Target::Plain).unwrap().source.uti, HTML);
        s.items[0].data[2].payload = Payload::Promised { size: Some(0) };
        assert!(inspect(&s).is_none());
    }
    #[test]
    fn details_are_bounded_and_opaque_names_stay_local() {
        for t in [
            "private-label",
            "org.custom.secret",
            "secret flag",
            "public.123456",
            "dyn.private",
            "public.test\nname",
            "file:///Users/other",
            "未公开名字",
        ] {
            let s = sample(&[NOTES, HTML, UTF8, t]);
            assert!(inspect(&s).is_none());
            let detail = skipped_note(&s).unwrap().system_type.unwrap();
            assert!(detail.contains("文本、HTML"));
            assert!(!detail.contains(t));
            assert!(detail.encode_utf16().count() <= 52);
        }
        assert_eq!(
            system_format("public.utf8-plain-text").as_deref(),
            Some(UTF8)
        );
    }
    #[test]
    fn one_explicit_representation_only() {
        let only_rtf = inspect(&sample(&[RTF, UTF8])).unwrap();
        assert_eq!(only_rtf.choice(Target::Html).unwrap().source.uti, RTF);
        let doc = inspect(&sample(&[HTML, RTF, UTF8, "com.apple.notes.richtext"])).unwrap();
        assert_eq!(doc.choice(Target::Plain).unwrap().source.uti, UTF8);
        assert_eq!(doc.choice(Target::Html).unwrap().source.uti, HTML);
        for bad in [
            UTF8,
            "public.file-url",
            "public.png",
            "org.nspasteboard.ConcealedType",
            "x-private",
        ] {
            assert!(inspect(&sample(&[UTF8, bad])).is_none())
        }
        assert!(inspect(&sample(&["com.apple.notes.richtext"])).is_none());
        let u = inspect(&sample(&["public.utf16-external-plain-text"]))
            .unwrap()
            .choice(Target::Plain)
            .unwrap();
        let text = " 前导 🍏\r\n  ";
        let data = [0xfeff]
            .into_iter()
            .chain(text.encode_utf16())
            .flat_map(u16::to_be_bytes)
            .collect();
        assert_eq!(
            prepare(u, Bytes::new(data)).unwrap().as_slice(),
            text.as_bytes()
        );
        assert!(prepare(u, Bytes::new(vec![0xff, 0xfe, 0, 0xd8])).is_none());
    }
}
