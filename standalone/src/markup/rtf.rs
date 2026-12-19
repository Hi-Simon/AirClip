// SPDX-License-Identifier: GPL-2.0-only
//! 只重建文字和基本排版控制字。不透传二进制对象、字段、隐藏内容和外部引用。
use super::{Buf, Bytes, payload};

#[derive(Clone, Copy)]
struct State {
    skip: bool,
    uc: usize,
    hidden: bool,
}
struct Output {
    plain: bool,
    buf: Buf,
    high: Option<u16>,
    html: bool,
    style: u8,
    applied: u8,
}
impl Output {
    // 浏览器通常不请求 Rich Text Format。只从现有解析器认可的可见字符和样式生成 HTML。
    fn format_run(&mut self) -> Option<()> {
        if self.applied == self.style {
            return Some(());
        }
        if self.applied != 0 {
            self.buf.add("</span>")?;
        }
        self.applied = self.style;
        if self.style == 0 {
            return Some(());
        }
        self.buf.add("<span style=\"")?;
        if self.style & 1 != 0 {
            self.buf.add("font-weight:bold;")?;
        }
        if self.style & 2 != 0 {
            self.buf.add("font-style:italic;")?;
        }
        if self.style & 12 != 0 {
            self.buf.add("text-decoration:")?;
            self.buf.add(match self.style & 12 {
                4 => "underline",
                8 => "line-through",
                _ => "underline line-through",
            })?;
            self.buf.add(";")?;
        }
        self.buf.add("\">")
    }
    fn update(&mut self, name: &str, num: Option<i32>) -> bool {
        let bit = match name {
            "b" => 1,
            "i" => 2,
            "ul" | "ulnone" => 4,
            "strike" => 8,
            "plain" => {
                self.style = 0;
                return true;
            }
            _ => return false,
        };
        if name == "ulnone" || num == Some(0) {
            self.style &= !bit
        } else {
            self.style |= bit
        }
        true
    }

    fn code(&mut self, unit: u16) -> Option<()> {
        if unit == 0 {
            return None;
        }
        if !self.plain {
            if matches!(unit, 32..=126) {
                if matches!(unit, 92 | 123 | 125) {
                    self.buf.add("\\")?
                }
                return self.buf.add((unit as u8 as char).encode_utf8(&mut [0; 4]));
            }
            return self.buf.add(&format!("\\u{}?", unit as i16));
        }
        if (0xd800..=0xdbff).contains(&unit) {
            if self.high.replace(unit).is_some() {
                return None;
            }
            return Some(());
        }
        let c = if let Some(hi) = self.high.take() {
            char::decode_utf16([hi, unit]).next()?.ok()?
        } else {
            char::from_u32(unit.into())?
        };
        if self.html {
            self.format_run()?;
            match c {
                '<' => return self.buf.add("&lt;"),
                '>' => return self.buf.add("&gt;"),
                '&' => return self.buf.add("&amp;"),
                _ => (),
            }
        }
        self.buf.add(c.encode_utf8(&mut [0; 4]))
    }
    fn control(&mut self, name: &str, num: Option<i32>) -> Option<()> {
        if self.html {
            if self.update(name, num) {
                return Some(());
            }
            if matches!(name, "par" | "line") {
                return self.buf.add("<br>");
            }
        }
        if self.plain {
            return match name {
                "par" | "line" => self.buf.add("\r\n"),
                "tab" | "cell" => self.buf.add("\t"),
                "emdash" => self.buf.add("—"),
                "endash" => self.buf.add("–"),
                "bullet" => self.buf.add("•"),
                "lquote" => self.buf.add("‘"),
                "rquote" => self.buf.add("’"),
                "ldblquote" => self.buf.add("“"),
                "rdblquote" => self.buf.add("”"),
                _ => Some(()),
            };
        }
        if matches!(
            name,
            "par"
                | "line"
                | "tab"
                | "b"
                | "i"
                | "ul"
                | "ulnone"
                | "strike"
                | "super"
                | "sub"
                | "nosupersub"
                | "plain"
                | "pard"
                | "ql"
                | "qr"
                | "qc"
                | "qj"
                | "emdash"
                | "endash"
                | "bullet"
                | "lquote"
                | "rquote"
                | "ldblquote"
                | "rdblquote"
        ) || name == "fs" && num.is_some_and(|v| (1..=3276).contains(&v))
        {
            self.buf.add("\\")?;
            self.buf.add(name)?;
            if let Some(n) = num.filter(|_| matches!(name, "b" | "i" | "ul" | "strike" | "fs")) {
                self.buf.add(&n.to_string())?;
            }
            self.buf.add(" ")?;
        }
        Some(())
    }
}
pub fn rtf(data: Bytes) -> Option<Bytes> {
    parse(&data, false)
}
pub fn plain_rtf(data: Bytes) -> Option<Bytes> {
    parse(&data, true)
}
fn western(b: u8) -> u16 {
    const WINDOWS: &[u16; 32] = &[
        8364, 65533, 8218, 402, 8222, 8230, 8224, 8225, 710, 8240, 352, 8249, 338, 65533, 381,
        65533, 65533, 8216, 8217, 8220, 8221, 8226, 8211, 8212, 732, 8482, 353, 8250, 339, 65533,
        382, 376,
    ];
    if (128..160).contains(&b) {
        WINDOWS[b as usize - 128]
    } else {
        b.into()
    }
}
pub fn html_rtf(data: Bytes) -> Option<Bytes> {
    convert(&data, true, true)
}
fn parse(input: &[u8], plain: bool) -> Option<Bytes> {
    convert(input, plain, false)
}
fn convert(input: &[u8], plain: bool, html: bool) -> Option<Bytes> {
    let mut src = payload(input)?.trim_ascii();
    if !src.starts_with(br"{\rtf1") || !src.ends_with(b"}") {
        return None;
    }
    let mut state = State {
        skip: false,
        uc: 1,
        hidden: false,
    };
    let mut out = Output {
        plain,
        buf: Buf::new(),
        high: None,
        html,
        style: 0,
        applied: 0,
    };
    let mut stack = Vec::new();
    let mut fallback = 0usize;
    let mut ansi = 1252;
    let mut visible = false;
    while let Some((&b, rest)) = src.split_first() {
        src = rest;
        let val = match b {
            b'{' => {
                if stack.len() >= 512 {
                    return None;
                }
                stack.push((state, out.style));
                fallback = 0;
                if !plain {
                    out.buf.add(if stack.len() == 1 {
                        "{\\rtf1\\ansi\\uc1 "
                    } else {
                        "{"
                    })?
                }
                continue;
            }
            b'}' => {
                (state, out.style) = stack.pop()?;
                fallback = 0;
                if stack.is_empty() && !src.is_empty() {
                    return None;
                }
                if !plain {
                    out.buf.add("}")?
                }
                continue;
            }
            b'\r' | b'\n' => continue,
            b'\\' => {
                let (&op, tail) = src.split_first()?;
                src = tail;
                match op {
                    b'*' => {
                        state.skip = true;
                        continue;
                    }
                    b'\\' | b'{' | b'}' => op.into(),
                    b'~' => 160,
                    b'_' => 8209,
                    b'\'' => {
                        let oct = u8::from_str_radix(std::str::from_utf8(src.get(..2)?).ok()?, 16)
                            .ok()?;
                        src = &src[2..];
                        if oct > 127 && ansi != 1252 && !state.skip && fallback == 0 {
                            return None;
                        }
                        western(oct)
                    }
                    c if c.is_ascii_alphabetic() => {
                        let n = src.iter().take_while(|b| b.is_ascii_alphabetic()).count();
                        if n > 63 {
                            return None;
                        }
                        let name = std::str::from_utf8(&rest[..n + 1]).ok()?;
                        src = &src[n..];
                        let sign = usize::from(src.starts_with(b"-"));
                        let count = sign
                            + src[sign..]
                                .iter()
                                .take_while(|b| b.is_ascii_digit())
                                .count();
                        let num = if count == 0 {
                            None
                        } else {
                            Some(
                                std::str::from_utf8(&src[..count])
                                    .ok()?
                                    .parse::<i32>()
                                    .ok()?,
                            )
                        };
                        src = &src[count..];
                        src = src.strip_prefix(b" ").unwrap_or(src);
                        match name {
                            "bin" => return None,
                            "fonttbl" | "colortbl" | "stylesheet" | "header" | "footer"
                            | "generator" | "info" | "object" | "objdata" | "pict"
                            | "nonshppict" | "shppict" | "field" | "fldinst" | "filetbl"
                            | "datafield" | "datastore" | "xmlopen" | "xmlattrname"
                            | "xmlattrvalue" | "listtable" | "listoverridetable" | "rsidtbl"
                            | "themedata" | "colorschememapping" | "annotation" | "author"
                            | "deleted" | "private" | "docvar" | "xmlnstbl" | "listtext"
                            | "pntext" => state.skip = true,
                            "v" => state.hidden = num != Some(0),
                            "uc" => state.uc = usize::try_from(num?).ok()?.min(255),
                            "ansicpg" if !state.skip => ansi = num?,
                            "u" => {
                                let u = num?;
                                if !(-32768..=65535).contains(&u) {
                                    return None;
                                }
                                if !state.skip && !state.hidden {
                                    out.code(u as u16)?;
                                    visible = true
                                }
                                fallback = state.uc;
                            }
                            _ if !state.skip && !state.hidden => out.control(name, num)?,
                            _ => (),
                        }
                        continue;
                    }
                    _ => continue,
                }
            }
            _ if b >= 128 && ansi != 1252 && !state.skip && fallback == 0 => return None,
            _ => western(b),
        };
        if fallback > 0 {
            fallback -= 1;
            continue;
        }
        if !state.skip && !state.hidden {
            visible = true;
            out.code(val)?
        }
    }
    if !visible || !stack.is_empty() || out.high.is_some() {
        return None;
    }
    if html {
        out.style = 0;
        out.format_run()?;
    }
    out.buf.finish()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rtf_only_notes_for_html_editors() {
        let rich=br"{\rtf1\ansi\uc0 {\b \u33529\u26524  96} <>& {\i italic{\ul underline}}\par {\*\private SECRET}\u-10180\u-8369}";
        let result = html_rtf(Bytes::new(rich.to_vec())).unwrap();
        let s = std::str::from_utf8(&result).unwrap();
        assert!(s.contains("font-weight:bold;\">苹果 96</span>"));
        assert!(s.contains("font-style:italic;") && s.contains("text-decoration:underline;"));
        assert!(s.contains("&lt;&gt;&amp;") && s.contains("<br>"));
        assert!(s.ends_with("🍏") && !s.contains("SECRET"));
    }
    #[test]
    fn native_unicode_basic_styles_and_no_objects() {
        let sample=br"{\rtf1\ansi{\fonttbl PRIVATE;}{\b bold}\par \u20013?\u-10180?\u-8322? {\i italic}{\object PRIVATE}{\*\alien PRIVATE}{\v PRIVATE}}";
        let plain = parse(sample, true).unwrap();
        assert_eq!(std::str::from_utf8(&plain).unwrap(), "bold\r\n中🍾 italic");
        let doc = parse(sample, false).unwrap();
        let s = std::str::from_utf8(&doc).unwrap();
        assert!(!s.contains("PRIVATE") && s.contains("\\b ") && s.contains("\\i "));
        assert_eq!(*parse(&doc, true).unwrap(), *plain);
        for bad in [
            br"{\rtf1\bin1 a}".as_slice(),
            br"{\rtf1 x",
            br"{\rtf1 x}junk}",
            br"{\rtf1\u999999999?}",
        ] {
            assert!(parse(bad, false).is_none())
        }
    }
}
