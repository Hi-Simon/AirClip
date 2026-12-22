// SPDX-License-Identifier: GPL-2.0-only
//! 延迟渲染普通位图和 GIF/HEIF 首帧。动图、HEIC 和 HEIF 原始表示另行提供。
//! 普通 PNG/JPEG 发送重建像素，原始表示可包含元数据。
use zeroize::{Zeroize, Zeroizing};
pub const MAX_WIRE: usize = crate::resource::DATA;
const HEADER: usize = 124;
pub const MAX_DIB: usize = HEADER + (u32::MAX as usize & !3);
const MASKS: [u32; 4] = [0xff0000, 0xff00, 0xff, 0xff000000];
pub type Bytes = Zeroizing<Vec<u8>>;

// 同一工作线程连续编解码时复用 COM 初始化，不缓存图片、工厂对象或正文。
// 只在第一次实际处理图片时取得引用，在线程离开这次会话时配对释放。
use std::{cell::Cell, marker::PhantomData, rc::Rc};
use windows_sys::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
thread_local! {
    static APARTMENT:Cell<(usize,bool)>=const {Cell::new((0,false))};
}
pub struct CodecSession(PhantomData<Rc<()>>);
impl CodecSession {
    pub fn begin() -> Self {
        let (level, held) = APARTMENT.get();
        APARTMENT.set((level + 1, held));
        Self(PhantomData)
    }
    fn ensure() {
        let (level, held) = APARTMENT.get();
        // SAFETY: 只增加当前线程的 COM 引用。调用失败时保留每次原生调用自检的逻辑。
        if level > 0
            && !held
            && unsafe { CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32) } >= 0
        {
            APARTMENT.set((level, true));
        }
    }
}
impl Drop for CodecSession {
    fn drop(&mut self) {
        let (level, held) = APARTMENT.get();
        APARTMENT.set((level - 1, held && level > 1));
        if level == 1 && held {
            // SAFETY: 不可跨线程移动。只释放 ensure 成功获得的那一个引用。
            unsafe { CoUninitialize() };
        }
    }
}

unsafe extern "C" {
    fn nc_decode(
        src: *const u8,
        len: u32,
        jpeg: i32,
        out: *mut u8,
        cap: u32,
        w: *mut u32,
        h: *mut u32,
    ) -> i32;
}
fn extent(w: usize, h: usize) -> Option<usize> {
    if w == 0 || h == 0 || w > i32::MAX as usize || h > i32::MAX as usize {
        return None;
    }
    let bytes = w.checked_mul(h)?.checked_mul(4)?;
    (bytes <= u32::MAX as usize).then_some(bytes)
}
fn u32at(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        data.get(offset..offset + 4)?.try_into().ok()?,
    ))
}
fn put(buf: &mut [u8], offset: usize, val: u32) {
    buf[offset..offset + 4].copy_from_slice(&val.to_le_bytes());
}
#[cfg(test)]
fn dib(w: usize, h: usize) -> Option<Bytes> {
    let mut b = Bytes::new(vec![0; HEADER + extent(w, h)?]);
    write_header(&mut b, w, h);
    Some(b)
}
fn write_header(b: &mut [u8], w: usize, h: usize) {
    b[..HEADER].fill(0);
    for (i, val) in [
        124,
        w as u32,
        (-(h as i32)) as u32,
        0x200001,
        3,
        (w * h * 4) as u32,
        0,
        0,
        0,
        0,
        MASKS[0],
        MASKS[1],
        MASKS[2],
        MASKS[3],
        0x73524742,
    ]
    .into_iter()
    .enumerate()
    {
        put(b, i * 4, val)
    }
    put(b, 108, 4);
}
// PNG 的 HGLOBAL 允许尾部填充。限制结构与必要块校验，像素解码仍由 WIC 逐帧判断。
fn png_length(b: &[u8]) -> Option<usize> {
    if !b.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") {
        return None;
    }
    let mut pos = 8usize;
    let (mut seen, mut has_pixels, mut ended, mut palette) = (false, false, false, false);
    while pos < b.len() {
        let n = u32::from_be_bytes(b.get(pos..pos + 4)?.try_into().ok()?) as usize;
        let start = pos + 4;
        let kind = b.get(start..start + 4)?;
        pos = pos.checked_add(n + 12)?;
        if pos > b.len() || pos > MAX_WIRE || !kind.iter().all(u8::is_ascii_alphabetic) {
            return None;
        }
        if kind[0].is_ascii_uppercase()
            && crc32fast::hash(&b[start..pos - 4]).to_be_bytes() != b[pos - 4..pos]
        {
            return None;
        }
        match kind {
            b"IHDR" if pos == 33 => (),
            b"PLTE" if !seen && !palette && (3..=768).contains(&n) && n.is_multiple_of(3) => {
                palette = true
            }
            b"IDAT" if !ended => {
                seen = true;
                has_pixels |= n != 0;
            }
            b"IEND" => return (has_pixels && n == 0).then_some(pos),
            b"acTL" | b"fcTL" | b"fdAT" => return None,
            _ if kind[0].is_ascii_uppercase() => return None,
            _ => ended |= seen,
        }
    }
    None
}
/// 在受限的内存流中解码为宽度固定的 BGRA。两次调用均校验边界。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    Png = 0,
    Jpeg = 1,
    Gif = 2,
    Heif = 3,
}
fn gif_length(b: &[u8]) -> Option<usize> {
    if !matches!(b.get(..6)?, b"GIF89a" | b"GIF87a") || b.len() < 14 {
        return None;
    }
    let word = |at| Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?) as usize);
    let table = |f: u8| if f & 128 != 0 { 6usize << (f & 7) } else { 0 };
    let (w, h) = (word(6)?, word(8)?);
    extent(w, h)?;
    let mut pos = 13 + table(b[10]);
    let mut seen = false;
    loop {
        match *b.get(pos)? {
            0x21 => {
                b.get(pos + 1)?;
                pos += 2;
            }
            0x2c => {
                let frame = b.get(pos + 1..pos + 10)?;
                let (fw, fh) = (word(pos + 5)?, word(pos + 7)?);
                if fw == 0 || fh == 0 || word(pos + 1)? + fw > w || word(pos + 3)? + fh > h {
                    return None;
                }
                pos += 10 + table(frame[8]);
                if !(2..=8).contains(b.get(pos)?) || *b.get(pos + 1)? == 0 {
                    return None;
                }
                pos += 1;
                seen = true;
            }
            0x3b if seen && b[pos + 1..].iter().all(|n| *n == 0) => return Some(pos + 1),
            _ => return None,
        }
        loop {
            let n = *b.get(pos)? as usize;
            pos += 1 + n;
            if n == 0 {
                break;
            }
        }
    }
}
fn heif_length(b: &[u8]) -> Option<usize> {
    let mut pos = 0;
    let (mut meta, mut mdat) = (false, false);
    while pos < b.len() {
        let rest = &b[pos..];
        if rest.len() <= 15 && rest.iter().all(|n| *n == 0) {
            break;
        }
        let mut n = u32::from_be_bytes(rest.get(..4)?.try_into().ok()?) as usize;
        let label = rest.get(4..8)?;
        let mut head = 8;
        if n == 1 {
            n = u64::from_be_bytes(rest.get(8..16)?.try_into().ok()?)
                .try_into()
                .ok()?;
            head = 16;
        } else if n == 0 {
            n = rest.len();
        }
        let payload = rest.get(head..n)?;
        if pos == 0 {
            if label != b"ftyp"
                || payload.len() < 8
                || !payload.len().is_multiple_of(4)
                || !payload.as_chunks::<4>().0.iter().enumerate().any(|(i, v)| {
                    i != 1 && matches!(v, b"heic" | b"heix" | b"hevc" | b"hevx" | b"mif1" | b"msf1")
                })
            {
                return None;
            }
        } else if label == b"meta" {
            meta = payload.len() > 4;
        } else if label == b"mdat" {
            mdat = !payload.is_empty();
        }
        pos += n;
    }
    (meta && mdat).then_some(pos)
}
pub fn encoded_length(b: &[u8], codec: Codec) -> Option<usize> {
    if b.is_empty() || b.len() > MAX_WIRE {
        return None;
    }
    match codec {
        Codec::Png => png_length(b),
        Codec::Jpeg => {
            (b.starts_with(&[0xff, 0xd8, 0xff]) && b.ends_with(&[0xff, 0xd9])).then_some(b.len())
        }
        Codec::Gif => gif_length(b),
        Codec::Heif => heif_length(b),
    }
}
pub struct Decoder<'a> {
    input: &'a [u8],
    codec: Codec,
    w: u32,
    h: u32,
    pub len: usize,
}
impl<'a> Decoder<'a> {
    pub fn new(input: &'a [u8], jpeg: bool) -> Option<Self> {
        Self::with_codec(input, if jpeg { Codec::Jpeg } else { Codec::Png })
    }
    pub fn with_codec(input: &'a [u8], codec: Codec) -> Option<Self> {
        let len = encoded_length(input, codec)?;
        CodecSession::ensure();
        // 已核对 PNG 头与块边界。常见小图由固定的 IHDR 读取尺寸，实际写入仍交给 WIC，
        // 它在写入前另行核实格式、像素数和缓冲区。大图和需方向变换的格式保留完整预检。
        if codec == Codec::Png {
            let w = u32::from_be_bytes(input.get(16..20)?.try_into().ok()?);
            let h = u32::from_be_bytes(input.get(20..24)?.try_into().ok()?);
            let size = extent(w as usize, h as usize)?;
            if size <= 16 * 1024 * 1024 {
                return Some(Self {
                    input: &input[..len],
                    codec,
                    w,
                    h,
                    len: HEADER + size,
                });
            }
        }
        let (mut w, mut h) = (0, 0);
        // SAFETY: 第一次只读尺寸，第二次提供验证过的连续输出区，不保存借用。
        if unsafe {
            nc_decode(
                input.as_ptr(),
                len as u32,
                codec as i32,
                std::ptr::null_mut(),
                0,
                &mut w,
                &mut h,
            )
        } == 0
        {
            return None;
        }
        Some(Self {
            input: &input[..len],
            codec,
            w,
            h,
            len: HEADER + extent(w as usize, h as usize)?,
        })
    }
    pub fn render(&self, out: &mut [u8]) -> Option<()> {
        if out.len() != self.len {
            return None;
        }
        write_header(out, self.w as usize, self.h as usize);
        self.render_pixels(&mut out[HEADER..])
    }
    // 有些编辑器只请求 40 字节头的 CF_DIB。直接解码到它的目标内存，不复制整帧。
    pub(crate) fn dib_len(&self) -> usize {
        self.len - HEADER + 40
    }
    pub(crate) fn render_dib(&self, out: &mut [u8]) -> Option<()> {
        if out.len() != self.dib_len() {
            return None;
        }
        let mut header = [0u8; HEADER];
        write_header(&mut header, self.w as usize, self.h as usize);
        out[..40].copy_from_slice(&header[..40]);
        put(out, 0, 40);
        put(out, 16, 0); // BI_RGB
        self.render_pixels(&mut out[40..])
    }
    fn render_pixels(&self, dst: &mut [u8]) -> Option<()> {
        let Self {
            input, codec, w, h, ..
        } = *self;
        let len = input.len();
        let (mut x, mut y) = (0, 0);
        if unsafe {
            nc_decode(
                input.as_ptr(),
                len as u32,
                codec as i32,
                dst.as_mut_ptr(),
                dst.len() as u32,
                &mut x,
                &mut y,
            )
        } == 0
            || (x, y) != (w, h)
        {
            return None;
        }
        Some(())
    }
}
pub fn decode(input: &[u8], jpeg: bool) -> Option<Bytes> {
    let d = Decoder::new(input, jpeg)?;
    let mut out = crate::resource::allocate(d.len)?;
    d.render(&mut out)?;
    Some(out)
}
/// DIB 的行可能自下向上。BI_RGB 的第 4 字节是保留位，只有明确标注 Alpha 掩码才保留它。
#[cfg(test)]
fn normalize(src: &[u8]) -> Option<Bytes> {
    normalize_owned(Bytes::new(src.to_vec()))
}
// WPF 的文件列表 + Bitmap 经 OLE 合成 DIBV5 时，标准头之后还可能多出一组 RGB 掩码。
// 只对这种来源、完整匹配的头与长度去掉多出的 12 字节；分两段复制，避免整图二次搬移。
// 同次生成的旧式 DIB 可能保留重复掩码却截短末尾像素，不用它覆盖可用的 DIBV5。
pub(crate) fn bitmap_parts(src: &[u8]) -> Option<(&[u8], &[u8])> {
    let base = match u32at(src, 0)? {
        124 if u32at(src, 52)? == 0 => 124,
        40 => 52,
        _ => return Some((src, &[])),
    };
    if u32at(src, 12)? != 0x200001
        || u32at(src, 16)? != 3
        || u32at(src, 32)? != 0
        || !MASKS[..3]
            .iter()
            .enumerate()
            .all(|(i, &m)| u32at(src, 40 + i * 4) == Some(m))
    {
        return Some((src, &[]));
    }
    let size = extent(
        u32at(src, 4)? as usize,
        (u32at(src, 8)? as i32).unsigned_abs() as usize,
    )?;
    if u32at(src, 20)? as usize != size {
        return Some((src, &[]));
    }
    let (header, rest) = src.split_at_checked(base)?;
    let masks = &src[40..52];
    if rest.len() == size + 12 && rest.starts_with(masks) {
        return Some((header, &rest[12..]));
    }
    if base == 52 && rest.len() == size && rest.starts_with(&masks[..12.min(size)]) {
        return None;
    }
    Some((src, &[]))
}

pub fn normalize_owned(mut out: Bytes) -> Option<Bytes> {
    let src = &out[..];
    if src.len() > MAX_DIB {
        return None;
    }
    let header = u32at(src, 0)? as usize;
    if !matches!(header, 40 | 108 | 124) || header > src.len() {
        return None;
    }
    let w = u32at(src, 4)? as usize;
    let signed = u32at(src, 8)? as i32;
    let h = signed.unsigned_abs() as usize;
    extent(w, h)?;
    let stride = match u32at(src, 12)? {
        0x180001 => 3,
        0x200001 => 4,
        _ => return None,
    };
    if u32at(src, 32)? != 0 || (header == 124 && (u32at(src, 112)? != 0 || u32at(src, 116)? != 0)) {
        return None;
    }
    let (start, alpha) = match u32at(src, 16)? {
        0 => (header, false),
        3 if stride == 4 => {
            for (index, mask) in MASKS[..3].iter().enumerate() {
                if u32at(src, 40 + index * 4)? != *mask {
                    return None;
                }
            }
            let mask = if header > 40 { u32at(src, 52)? } else { 0 };
            if !matches!(mask, 0 | 0xff000000) {
                return None;
            }
            (header.max(52), mask != 0)
        }
        _ => return None,
    };
    let row = (w * stride + 3) & !3;
    let used = start + row * h;
    src.get(..used)?;
    let len = HEADER + w * h * 4;
    if out.len() > len {
        out[len..].zeroize()
    }
    if len > out.capacity() {
        if !crate::resource::available(len) {
            return None;
        }
        let grow = len - out.len();
        out.try_reserve_exact(grow).ok()?;
    }
    out.resize(len, 0);
    // 从后向前扩展 24 位像素，预留新头，复用读取缓冲。行内复用时不踩到未读源字节。
    if stride == 4 {
        out.copy_within(start..used, HEADER);
        if !alpha {
            for px in out[HEADER..].as_chunks_mut::<4>().0 {
                px[3] = 255
            }
        }
    } else {
        for y in (0..h).rev() {
            for x in (0..w).rev() {
                let from = start + y * row + x * 3;
                let dst = HEADER + (y * w + x) * 4;
                out.copy_within(from..from + 3, dst);
                out[dst + 3] = 255;
            }
        }
    }
    if signed > 0 {
        for y in 0..h / 2 {
            let (low, high) = out[HEADER..].split_at_mut((h - y - 1) * 4 * w);
            low[y * 4 * w..(y + 1) * 4 * w].swap_with_slice(&mut high[..4 * w]);
        }
    }
    write_header(&mut out, w, h);
    Some(out)
}
// PNG 编码器只写压缩数据。按块扩展，避免为纯色长截图预留第二份整图。
// 一旦当前设备协议无法表达长度或系统余量不够，本次转换失败，不发布截断的图片。
struct PngOutput {
    bytes: Bytes,
    estimate: usize,
}
impl std::io::Write for PngOutput {
    fn write(&mut self, src: &[u8]) -> std::io::Result<usize> {
        use std::io::ErrorKind;
        let end = self
            .bytes
            .len()
            .checked_add(src.len())
            .filter(|&v| v <= MAX_WIRE)
            .ok_or(ErrorKind::InvalidData)?;
        if end > self.bytes.capacity() {
            let old = self.bytes.capacity();
            let step = old.saturating_mul(2).max(4096).min(self.estimate).max(end);
            // 小图和易压缩的屏幕内容按实增长。累计超过估计值的 1/16 后，
            // 若余量允许就一次预留，避免高熵照片临近完成时再复制近一整张图。
            let mut room = if end >= (self.estimate / 16).max(256 * 1024) {
                self.estimate.max(end)
            } else {
                step
            };
            if !crate::resource::available(room) {
                room = step;
                if !crate::resource::available(room) {
                    return Err(ErrorKind::OutOfMemory.into());
                }
            }
            // 扩容时仍由 Zeroizing 释放原缓冲，避免未清理的压缩片段散落在堆上。
            let mut next = Bytes::new(Vec::new());
            next.try_reserve_exact(room)
                .map_err(|_| ErrorKind::OutOfMemory)?;
            next.extend_from_slice(&self.bytes);
            self.bytes = next;
        }
        self.bytes.extend_from_slice(src);
        Ok(src.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// 只编码 normalize/decode 创建的 DIBV5。按行重建像素，不复制来源元数据。
pub fn encode(mut image: Bytes) -> Option<Bytes> {
    use std::io::Write;
    let w = u32at(&image, 4)? as usize;
    let h = (u32at(&image, 8)? as i32).unsigned_abs() as usize;
    if image.len() != HEADER + extent(w, h)? || u32at(&image, 0)? != 124 {
        return None;
    }
    let src = &mut image[HEADER..];
    let opaque = src.as_chunks::<4>().0.iter().all(|p| p[3] == 255);
    let stride = w * if opaque { 3 } else { 4 };
    // 编码器保留上行、本行和过滤缓冲。先检查宽图需要的临时空间。
    if !crate::resource::available(stride.checked_mul(3)?.checked_add(512 * 1024)?) {
        return None;
    }
    let raw = stride * h + h;
    let mut output = PngOutput {
        bytes: Bytes::new(Vec::new()),
        estimate: (raw + raw / 32 + 65536).min(MAX_WIRE),
    };
    let mut encoder = png::Encoder::new(&mut output, w as u32, h as u32);
    encoder.set_color(if opaque {
        png::ColorType::Rgb
    } else {
        png::ColorType::Rgba
    });
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_deflate_compression(png::DeflateCompression::Level(1));
    encoder.set_filter(png::Filter::Up);
    let mut writer = encoder.write_header().ok()?;
    {
        let mut stream = writer
            .stream_writer_with_size(raw.clamp(1024, 65536))
            .ok()?;
        for line in src.chunks_exact_mut(w * 4) {
            // 只在所有像素都不透明时省略 Alpha。先取完整源像素再向前写，避免覆盖。
            if opaque {
                for x in 0..w {
                    let i = x * 4;
                    let rgb = [line[i + 2], line[i + 1], line[i]];
                    line[x * 3..x * 3 + 3].copy_from_slice(&rgb);
                }
            } else {
                for pixel in line.as_chunks_mut::<4>().0 {
                    pixel.swap(0, 2);
                }
            }
            stream.write_all(&line[..stride]).ok()?;
        }
        stream.finish().ok()?;
    }
    writer.finish().ok()?;
    (png_length(&output.bytes)? == output.bytes.len()).then_some(output.bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn animated_gif_and_heif_are_not_converted_on_the_native_path() {
        let mut gif = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff".to_vec();
        for b in [0x44, 0x4c] {
            gif.extend_from_slice(b"\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02");
            gif.extend_from_slice(&[b, 1, 0]);
        }
        gif.push(0x3b);
        assert_eq!(encoded_length(&gif, Codec::Gif), Some(gif.len()));
        let d = Decoder::with_codec(&gif, Codec::Gif).unwrap();
        let mut preview = vec![0; d.len];
        d.render(&mut preview).unwrap();
        assert_eq!(preview.len(), 128);
        gif.push(0);
        assert_eq!(encoded_length(&gif, Codec::Gif), Some(gif.len() - 1));
        gif.push(0x41);
        assert_eq!(encoded_length(&gif, Codec::Gif), None);
        let sample = b"\0\0\0\x10ftypheic\0\0\0\0\0\0\0\x10meta12345678\0\0\0\x09mdatx";
        assert_eq!(encoded_length(sample, Codec::Heif), Some(sample.len()));
        assert_eq!(
            encoded_length(&sample[..sample.len() - 1], Codec::Heif),
            None
        );
        assert_eq!(
            encoded_length(b"\0\0\0\x10ftypavif\0\0\0\0", Codec::Heif),
            None
        );
    }
    #[test]
    fn opaque_channels_round_trip_odd_rows_and_transparency() {
        let _session = CodecSession::begin();
        for (w, h) in [(1, 1), (1, 17), (3, 2), (9, 11), (73, 37), (257, 33)] {
            let mut src = dib(w, h).unwrap();
            for (i, p) in src[HEADER..].as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let m = i as u8;
                p.copy_from_slice(&[m, m.wrapping_mul(7), !m, 255]);
            }
            for a in [255, 254, 128, 0] {
                *src.last_mut().unwrap() = a;
                let png = encode(src.clone()).unwrap();
                assert_eq!(png[25], if a == 255 { 2 } else { 6 });
                assert_eq!(decode(&png, false).unwrap(), src);
            }
        }
    }
    #[test]
    fn wpf_bitmap_and_drop_list_keep_first_and_last_pixels() {
        // 非交互窗口站中，WPF SetFileDropList + SetImage + SetDataObject(true) 的两组人工像素。
        for (v5, dib, expected) in [
            (
                "7C0000000200000001000000010020000300000008000000000000000000000000000000000000000000FF0000FF0000FF0000000000000042475273000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000040000000000000000000000000000000000FF0000FF0000FF0000000A1E32FF646E78FF",
                "280000000200000001000000010020000300000008000000000000000000000000000000000000000000FF0000FF0000FF0000000000FF0000FF0000",
                "0A1E32FF646E78FF",
            ),
            (
                "7C0000000300000002000000010020000300000018000000000000000000000000000000000000000000FF0000FF0000FF0000000000000042475273000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000040000000000000000000000000000000000FF0000FF0000FF0000001F2123FF6E7378FF2C2B2AFF0A1E32FF646E78FF14283CFF",
                "280000000300000002000000010020000300000018000000000000000000000000000000000000000000FF0000FF0000FF0000000000FF0000FF0000FF0000001F2123FF6E7378FF2C2B2AFF",
                "0A1E32FF646E78FF14283CFF1F2123FF6E7378FF2C2B2AFF",
            ),
        ] {
            let bytes = |s: &str| {
                (0..s.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
                    .collect::<Vec<u8>>()
            };
            let data = bytes(v5);
            let (head, body) = bitmap_parts(&data).unwrap();
            assert_eq!(head.len(), HEADER);
            let original = [head, body].concat();
            let plain = bitmap_parts(&original).unwrap();
            assert_eq!(plain.0, original.as_slice());
            assert!(plain.1.is_empty());
            let image = normalize(&original).unwrap();
            let png = encode(image).unwrap();
            let rendered = decode(&png, false).unwrap();
            assert_eq!(&rendered[HEADER..], bytes(expected).as_slice());
            assert!(bitmap_parts(&bytes(dib)).is_none());
        }
    }
    #[test]
    fn opaque_tall_and_large_png_use_checked_output() {
        let _session = CodecSession::begin();
        for (w, h) in [(1, 65_535), (1, 100_001), (65_536, 1), (2048, 2049)] {
            let mut src = dib(w, h).unwrap();
            for (i, p) in src[HEADER..].as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let mut color = if w == 1 {
                    (i as u32).wrapping_mul(2_654_435_761)
                } else {
                    (i as u32) & 255
                };
                color |= 0xff000000;
                p.copy_from_slice(&color.to_le_bytes());
            }
            let png = encode(src.clone()).unwrap();
            assert_eq!(png[25], 2);
            assert_eq!(decode(&png, false).unwrap(), src);
        }
    }
    #[test]
    fn png_dimensions_and_pixels_are_checked_before_publication() {
        let original = encode(dib(7, 3).unwrap()).unwrap();
        let d = Decoder::new(&original, false).unwrap();
        assert!(d.render(&mut [0u8; 64]).is_none());
        let mut forged = original.clone();
        for w in [0, u32::MAX] {
            forged[16..20].copy_from_slice(&w.to_be_bytes());
            assert!(Decoder::new(&forged, false).is_none());
        }
        let mut missing = original.clone();
        let marker = missing.windows(4).position(|w| w == b"IDAT").unwrap();
        missing[marker..marker + 4].copy_from_slice(b"JUNK");
        assert!(decode(&missing, false).is_none());
        let mut corrupt = original.clone();
        corrupt[marker + 4] ^= 1;
        assert!(encoded_length(&corrupt, Codec::Png).is_none());
        let mut padded = original.clone();
        padded.extend_from_slice(&[0; 8]);
        assert_eq!(encoded_length(&padded, Codec::Png), Some(original.len()));
        assert_eq!(decode(&padded, false), decode(&original, false));
        let mut truncated = original.clone();
        truncated.truncate(marker + 4);
        assert!(decode(&truncated, false).is_none());
    }
    #[test]
    fn safe_roundtrip() {
        let mut b = dib(3, 2).unwrap();
        b[124..].copy_from_slice(&[
            0, 0, 255, 255, 255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 0, 0, 11, 12, 13, 128, 1, 2, 3,
            255,
        ]);
        assert_eq!(normalize(&b).unwrap(), b);
        let png = encode(b.clone()).expect("按行 PNG 编码");
        assert!(png.len() < 1024);
        assert_eq!(decode(&png, false).expect("系统 PNG 解码"), b);
        assert!(decode(&png, true).is_none());
        assert!(decode(&png[..png.len() - 1], false).is_none());
    }
    #[test]
    fn jpeg_orientation_and_pixels() {
        // 6 × 4 的单色合成压缩样本，仅编入测试。
        let hex = "FFD8FFE000104A46494600010101006000600000FFDB0043000302020302020303030304030304050805050404050A070706080C0A0C0C0B0A0B0B0D0E12100D0E110E0B0B1016101113141515150C0F171816141812141514FFDB00430103040405040509050509140D0B0D1414141414141414141414141414141414141414141414141414141414141414141414141414141414141414141414141414FFC00011080004000603012200021101031101FFC4001F0000010501010101010100000000000000000102030405060708090A0BFFC400B5100002010303020403050504040000017D01020300041105122131410613516107227114328191A1082342B1C11552D1F02433627282090A161718191A25262728292A3435363738393A434445464748494A535455565758595A636465666768696A737475767778797A838485868788898A92939495969798999AA2A3A4A5A6A7A8A9AAB2B3B4B5B6B7B8B9BAC2C3C4C5C6C7C8C9CAD2D3D4D5D6D7D8D9DAE1E2E3E4E5E6E7E8E9EAF1F2F3F4F5F6F7F8F9FAFFC4001F0100030101010101010101010000000000000102030405060708090A0BFFC400B51100020102040403040705040400010277000102031104052131061241510761711322328108144291A1B1C109233352F0156272D10A162434E125F11718191A262728292A35363738393A434445464748494A535455565758595A636465666768696A737475767778797A82838485868788898A92939495969798999AA2A3A4A5A6A7A8A9AAB2B3B4B5B6B7B8B9BAC2C3C4C5C6C7C8C9CAD2D3D4D5D6D7D8D9DAE2E3E4E5E6E7E8E9EAF2F3F4F5F6F7F8F9FAFFDA000C03010002110311003F00D8A28A2BF990FE1A3FFFD9";
        let buf: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        let out = decode(&buf, true).expect("合成 JPEG");
        assert_eq!(u32at(&out, 4), Some(6));
        assert_eq!(u32at(&out, 8), Some((-4i32) as u32));
        assert!(out[125] > 170 && out[124] < 70 && out[126] < 70 && out[127] == 255);
        let mut rotated = vec![
            0xff, 0xd8, 0xff, 0xe1, 0, 34, 69, 120, 105, 102, 0, 0, 73, 73, 42, 0, 8, 0, 0, 0, 1,
            0, 18, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
        ];
        rotated.extend_from_slice(&buf[2..]);
        let turned = decode(&rotated, true).unwrap();
        assert_eq!(u32at(&turned, 4), Some(4));
        assert_eq!(u32at(&turned, 8), Some((-6i32) as u32));
    }
    #[test]
    fn bottom_up_rgb() {
        let mut b = vec![0; 48];
        for (i, v) in [40, 1, 2, 0x180001].into_iter().enumerate() {
            put(&mut b, i * 4, v)
        }
        b[40..].copy_from_slice(&[1, 2, 3, 77, 4, 5, 6, 88]);
        assert_eq!(
            &normalize(&b).unwrap()[124..],
            &[4, 5, 6, 255, 1, 2, 3, 255]
        );
        for i in 0..48 {
            assert!(normalize(&b[..i]).is_none())
        }
        put(&mut b, 8, 0x80000000);
        assert!(normalize(&b).is_none());
    }
    #[test]
    fn refuse_linked_profiles_and_oversize() {
        for off in [40, 44, 48, 52] {
            let mut invalid_mask = dib(2, 2).unwrap();
            put(&mut invalid_mask, off, 0x33);
            assert!(normalize(&invalid_mask).is_none());
        }
        let mut b = dib(1, 1).unwrap();
        put(&mut b, 112, 124);
        assert!(normalize(&b).is_none());
        assert!(dib(0, 2).is_none() && dib(8193, 1).is_some() && extent(2049, 2048).is_some());
        assert!(extent(usize::MAX, 2).is_none() && extent(65536, 65536).is_none());
        for x in [
            0, 1, 2, 7, 20, 34, 35, 36, 37, 40, 43, 48, 108, 124, 128, 129, 2000,
        ] {
            for v in [0, 1, 0xff] {
                let invalid = vec![v; x];
                assert!(
                    normalize(&invalid).is_none()
                        && decode(&invalid, false).is_none()
                        && decode(&invalid, true).is_none()
                );
            }
        }
    }
}
