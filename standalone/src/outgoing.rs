// SPDX-License-Identifier: GPL-2.0-only
//! Windows 提供方。大文本不保留整份 UTF-8 副本，多格式只处理手机实际索取的一种。
#[cfg(test)]
use crate::station as win;
#[cfg(not(test))]
use crate::win;
use crate::{
    body::{CHUNK, Part, Source},
    pixels::Bytes,
    resource::DATA,
    rich::{self, HTML, RTF, UTF8},
};
use zeroize::Zeroize;

pub enum Copy {
    Ready(rich::Text),
    Requested(Selection),
}
#[derive(Clone, Copy)]
pub struct Selection {
    hwnd: usize,
    seq: u32,
    html: bool,
    rtf: bool,
}

fn matches(approved: &str, units: &[u16]) -> bool {
    if approved.is_empty() {
        return false;
    }
    let mut count = 0;
    for (i, u) in approved.encode_utf16().enumerate() {
        if i >= 65536 {
            return false;
        }
        let Some(&actual) = units.get(i) else {
            return false;
        };
        if u != actual
            && !(i == 65535
                && u == 0xfffd
                && (0xd800..=0xdbff).contains(&actual)
                && units
                    .get(65536)
                    .is_some_and(|v| (0xdc00..=0xdfff).contains(v)))
        {
            return false;
        }
        count += 1;
    }
    units.get(count).is_some_and(|u| *u == 0 || count == 65536)
}

// 只有经本次宿主同意且序号仍匹配的内容才能登记。独立版没有宿主回复，走相同隐私检查。
pub fn select(hwnd: usize, seq: u32, approved: Option<&str>) -> Option<Copy> {
    let (plain, html, rtf) = win::text_types(hwnd, seq)?;
    if plain {
        let delay = if approved.is_none() && (html || rtf) {
            true
        } else {
            win::with_units(hwnd, seq, |units| {
                if units.first().copied()? == 0 || approved.is_some_and(|a| !matches(a, units)) {
                    return None;
                }
                Some(html || rtf || !units[..units.len().min(16385)].contains(&0))
            })?
        };
        if delay {
            return Some(Copy::Requested(Selection {
                hwnd,
                seq,
                html,
                rtf,
            }));
        }
    }
    // 只有富格式、没有 Unicode 表示时，需先生成可读的纯文本后备格式。
    win::capture_rich(hwnd, seq, approved).map(Copy::Ready)
}

#[derive(Default)]
struct Cursor {
    unit: usize,
    tail: [u8; 4],
    count: usize,
}
impl Drop for Cursor {
    fn drop(&mut self) {
        self.tail.zeroize()
    }
}
impl Cursor {
    // 片尾截在 UTF-8 中间时，最多携带三个字节，UTF-16 游标始终在码点边界。
    fn read(&mut self, units: &[u16], mut dst: &mut [u8]) -> Option<()> {
        if self.count != 0 {
            let n = self.count.min(dst.len());
            dst[..n].copy_from_slice(&self.tail[..n]);
            self.tail.copy_within(n..self.count, 0);
            self.count -= n;
            dst = &mut dst[n..];
        }
        let mut chars = char::decode_utf16(units.get(self.unit..)?.iter().copied());
        while !dst.is_empty() {
            let c = chars.next()?.ok()?;
            if c == '\0' {
                return None;
            }
            self.unit += c.len_utf16();
            if dst.len() >= c.len_utf8() {
                let n = c.encode_utf8(dst).len();
                dst = &mut dst[n..];
            } else {
                let n = c.encode_utf8(&mut self.tail).len();
                dst.copy_from_slice(&self.tail[..dst.len()]);
                self.tail.copy_within(dst.len()..n, 0);
                self.count = n - dst.len();
                break;
            }
        }
        Some(())
    }
}
fn count_piece(units: &[u16], start: usize) -> Option<(usize, usize, bool)> {
    let rest = units.get(start..)?;
    let mut end = rest.len().min(CHUNK);
    let final_piece = if let Some(i) = rest[..end].iter().position(|u| *u == 0) {
        end = i;
        true
    } else {
        if end == rest.len() {
            return None;
        }
        if (0xd800..=0xdbff).contains(&rest[end - 1]) {
            end -= 1;
        }
        false
    };
    let n = char::decode_utf16(rest[..end].iter().copied())
        .try_fold(0usize, |n, c| n.checked_add(c.ok()?.len_utf8()))?;
    Some((end, n, final_piece))
}
impl Selection {
    async fn measure(&self) -> Option<usize> {
        let (mut at, mut bytes) = (0usize, 0usize);
        loop {
            let (units, len, done) = win::with_units(self.hwnd, self.seq, |u| count_piece(u, at))?;
            at = at.checked_add(units)?;
            bytes = bytes.checked_add(len)?;
            if bytes > DATA {
                return None;
            }
            if done {
                return (bytes > 0).then_some(bytes);
            }
            crate::body::progress();
            tokio::task::yield_now().await;
        }
    }
    pub fn open(self) -> Supply {
        Supply {
            info: self,
            active: None,
        }
    }
}
struct Current {
    part: Part,
    at: usize,
    len: usize,
    cursor: Cursor,
    style: Option<Bytes>,
}
pub struct Supply {
    info: Selection,
    active: Option<Current>,
}
impl Source for Supply {
    fn parts(&self) -> Vec<Part> {
        [(HTML, self.info.html), (RTF, self.info.rtf), (UTF8, true)]
            .into_iter()
            .filter_map(|(uti, present)| {
                present.then_some(Part {
                    index: 0,
                    uti,
                    size: 0,
                })
            })
            .collect()
    }
    fn declared(&self, _: Part) -> Option<usize> {
        None
    }
    fn length(&self, p: Part) -> Option<usize> {
        Some(self.active.as_ref().filter(|a| a.part == p)?.len)
    }
    async fn start(&mut self, p: Part) -> Option<()> {
        if self.active.is_some() || !self.parts().contains(&p) {
            return None;
        }
        let i = self.info;
        let (style, len) = if p.uti == UTF8 {
            (None, i.measure().await?)
        } else {
            // 不兼容的富格式不能原样透传，必要时用同一版本的可见文字安全重建。
            let data = win::style(i.hwnd, i.seq, p.uti == HTML).or_else(|| {
                let s = win::capture_text(i.hwnd, i.seq)?;
                crate::markup::fallback(&s, p.uti == HTML)
            })?;
            let data = if p.uti == HTML {
                crate::markup::for_phone(data)?
            } else {
                data
            };
            let len = data.len();
            (Some(data), len)
        };
        self.active = Some(Current {
            part: p,
            at: 0,
            len,
            cursor: Cursor::default(),
            style,
        });
        Some(())
    }
    async fn read(&mut self, p: Part, at: usize, buf: &mut [u8]) -> Option<()> {
        let a = self.active.as_mut()?;
        let end = at.checked_add(buf.len())?;
        if a.part != p || a.at != at || end > a.len {
            return None;
        }
        if let Some(data) = &a.style {
            buf.copy_from_slice(data.get(at..end)?)
        } else {
            win::with_units(self.info.hwnd, self.info.seq, |u| a.cursor.read(u, buf))?;
        }
        a.at = end;
        Some(())
    }
    async fn finish(&mut self, p: Part) -> Option<()> {
        let a = self.active.take()?;
        (a.part == p && a.at == a.len && a.cursor.count == 0).then_some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn codepoints_across_every_small_boundary() {
        let s = format!(
            "{}🍎中\r\n A{}😊",
            "a".repeat(65535),
            "中文🍎ab".repeat(8960)
        );
        let units: Vec<_> = s.encode_utf16().chain([0, 3, 4]).collect();
        let truncated = String::from_utf16_lossy(&units[..65536]);
        assert!(matches(&truncated, &units));
        assert!(!matches("a", &units) && !matches("", &units));
        let (mut at, mut n) = (0, 0);
        loop {
            let (used, size, last) = count_piece(&units, at).unwrap();
            at += used;
            n += size;
            if last {
                break;
            }
        }
        assert_eq!(n, s.len());
        for step in [1, 2, 3, 4, 13, 65535, 65536, 65537] {
            let mut c = Cursor::default();
            let mut result = vec![0; n];
            for buf in result.chunks_mut(step) {
                c.read(&units, buf).unwrap()
            }
            assert_eq!(c.count, 0);
            assert!(s.as_bytes() == result);
        }
        assert_eq!(count_piece(&[0x61, 0x62], 0), None);
        assert_eq!(count_piece(&[0xd800, 0], 0), None);
        assert!(!matches(&truncated, &units[..65536]));
    }
}
