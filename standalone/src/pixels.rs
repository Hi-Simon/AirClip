// SPDX-License-Identifier: GPL-2.0-only
//! 可控的单帧图片。只接收内存中的 PNG/JPEG 与明确的 24/32 位 DIB。
//! 重建像素后编码，剪贴板中的源路径、EXIF、ICC 及 GPS 不随之复制。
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
    fn nc_encode(src: *mut u8, len: u32, w: u32, h: u32, out: *mut u8, cap: u32) -> u32;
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
// PNG 的 HGLOBAL 可有尾部填充，忽略 IEND 之后的字节，拒绝动画和过大的元数据。
fn png_length(b: &[u8]) -> Option<usize> {
    if !b.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") {
        return None;
    }
    let mut pos = 8usize;
    while pos < b.len() {
        let n = u32::from_be_bytes(b.get(pos..pos + 4)?.try_into().ok()?) as usize;
        let kind = b.get(pos + 4..pos + 8)?;
        pos = pos.checked_add(n + 12)?;
        if pos > b.len() || pos > MAX_WIRE {
            return None;
        }
        match kind {
            b"IEND" => return (n == 0).then_some(pos),
            b"acTL" | b"fcTL" | b"fdAT" => return None,
            _ => (),
        }
    }
    None
}
/// 在受限的内存流中解码为宽度固定的 BGRA。两次调用均校验边界。
pub struct Decoder<'a> {
    input: &'a [u8],
    jpeg: bool,
    w: u32,
    h: u32,
    pub len: usize,
}
impl<'a> Decoder<'a> {
    pub fn new(input: &'a [u8], jpeg: bool) -> Option<Self> {
        if input.is_empty() || input.len() > MAX_WIRE {
            return None;
        }
        let len = if jpeg {
            if !input.starts_with(&[0xff, 0xd8, 0xff]) || !input.ends_with(&[0xff, 0xd9]) {
                return None;
            }
            input.len()
        } else {
            png_length(input)?
        };
        CodecSession::ensure();
        let (mut w, mut h) = (0, 0);
        // SAFETY: 第一次只读尺寸，第二次提供验证过的连续输出区，不保存借用。
        if unsafe {
            nc_decode(
                input.as_ptr(),
                len as u32,
                jpeg as i32,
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
            jpeg,
            w,
            h,
            len: HEADER + extent(w as usize, h as usize)?,
        })
    }
    pub fn render(&self, out: &mut [u8]) -> Option<()> {
        let Self {
            input,
            jpeg,
            w,
            h,
            len,
        } = *self;
        if out.len() != len {
            return None;
        }
        write_header(out, w as usize, h as usize);
        let len = input.len();
        let (mut x, mut y) = (0, 0);
        let dst = &mut out[HEADER..];
        if unsafe {
            nc_decode(
                input.as_ptr(),
                len as u32,
                jpeg as i32,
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
/// 只编码 normalize/decode 创建的 DIBV5。返回实际长度，不长期持有最大缓冲区。
pub fn encode(mut image: Bytes) -> Option<Bytes> {
    let w = u32at(&image, 4)? as usize;
    let h = (u32at(&image, 8)? as i32).unsigned_abs() as usize;
    if image.len() != HEADER + extent(w, h)? || u32at(&image, 0)? != 124 {
        return None;
    }
    let cap = (image.len() + image.len() / 6 + 65536).min(MAX_WIRE);
    CodecSession::ensure();
    let mut tmp = crate::resource::allocate(cap)?;
    let src = &mut image[HEADER..];
    // SAFETY: 缓冲区不重叠，都由本函数持有，C++ 端二次检查后才执行转换。
    let n = unsafe {
        nc_encode(
            src.as_mut_ptr(),
            src.len() as u32,
            w as u32,
            h as u32,
            tmp.as_mut_ptr(),
            cap as u32,
        )
    } as usize;
    if n == 0 || n > tmp.len() || png_length(&tmp[..n])? != n {
        return None;
    }
    tmp.truncate(n);
    Some(tmp)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn safe_roundtrip() {
        let mut b = dib(3, 2).unwrap();
        b[124..].copy_from_slice(&[
            0, 0, 255, 255, 255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 0, 0, 11, 12, 13, 128, 1, 2, 3,
            255,
        ]);
        assert_eq!(normalize(&b).unwrap(), b);
        let png = encode(b.clone()).expect("系统 PNG 编码");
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
