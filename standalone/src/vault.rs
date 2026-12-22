// SPDX-License-Identifier: GPL-2.0-only
//! 仅当前用户、当前运行模式的 DPAPI 密文。没有明文临时文件，不复用 USB 配对。
use crate::Check;
use idevice::remote_pairing::{PeerDevice, RpPairingFile};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::PathBuf,
    ptr,
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB as Blob, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};
use zeroize::{Zeroize, Zeroizing};

const MAGIC: &[u8; 8] = b"NCWIFI01";
const MAX: usize = 16 * 1024;
// 只有普通桌面入口可在首次初始化时指定另一个保护域。插件仍兼容 0.7 的身份。
pub(crate) static DESKTOP_DOMAIN: std::sync::OnceLock<&'static [u8]> = std::sync::OnceLock::new();
pub struct Record {
    pub key: RpPairingFile,
    pub phone: [u8; 32],
    host_irk: [u8; 16],
}
impl Drop for Record {
    fn drop(&mut self) {
        self.host_irk.zeroize();
        self.phone.zeroize();
        if let Some(irk) = &mut self.key.alt_irk {
            irk.zeroize()
        }
    }
}

pub fn fingerprint(id: &str) -> Check<[u8; 32]> {
    let digits: String = id.chars().filter(|c| *c != '-').collect();
    if !matches!(digits.len(), 24 | 32 | 40)
        || id.len() > 48
        || !digits.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("设备没有提供可识别的配对标记");
    }
    let mut h = Sha256::new();
    h.update(b"NekoClip/wifi/approved/1\0");
    h.update(digits.to_ascii_lowercase());
    Ok(h.finalize().into())
}

pub(crate) fn path() -> Check<PathBuf> {
    let root = crate::DATA.get().ok_or("专用目录不可用")?;
    Ok(root.join(crate::PAIR_STORE.1))
}

pub(crate) fn dpapi(input: &[u8], seal: bool) -> Check<Zeroizing<Vec<u8>>> {
    protect(
        input,
        seal,
        DESKTOP_DOMAIN.get().copied().unwrap_or(crate::PAIR_STORE.0),
    )
}
pub(crate) fn protect(input: &[u8], seal: bool, domain: &[u8]) -> Check<Zeroizing<Vec<u8>>> {
    if !(1..=MAX).contains(&input.len()) || domain.is_empty() || domain.len() > 128 {
        return Err("无线记录大小无效");
    }
    let blob = |data: &[u8]| Blob {
        cbData: data.len() as u32,
        pbData: data.as_ptr().cast_mut(),
    };
    let data = blob(input);
    let entropy = blob(domain);
    let mut out = Blob::default();
    // SAFETY: DPAPI 不修改输入区，所有指针在调用期间有效，系统分配的输出始终清空并释放。
    unsafe {
        let ok = if seal {
            CryptProtectData(
                &data,
                ptr::null(),
                &entropy,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &data,
                ptr::null_mut(),
                &entropy,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 || out.pbData.is_null() {
            return Err("当前 Windows 用户的 DPAPI 校验失败");
        }
        let bytes = std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let res = if (1..=MAX).contains(&bytes.len()) {
            Ok(Zeroizing::new(bytes.to_vec()))
        } else {
            Err("系统返回的无线记录长度异常")
        };
        bytes.zeroize();
        LocalFree(out.pbData.cast());
        res
    }
}

pub fn vacant() -> Check<()> {
    if path()?.try_exists().map_err(|_| "无法确定已有配对状态")? {
        return Err("已有无线记录，拒绝重新配对或覆盖。请使用无线复核");
    }
    Ok(())
}
impl Record {
    pub fn create(key: RpPairingFile, host_irk: [u8; 16], peer: &PeerDevice) -> Check<Self> {
        if !peer.model.starts_with("iPhone")
            || peer.alt_irk.len() != 16
            || key.alt_irk() != Some(peer.alt_irk.as_slice())
        {
            return Err("配对对象不是可识别的 iPhone，未保存");
        }
        let phone = fingerprint(&peer.remotepairing_udid)?;
        let record = Self {
            key,
            phone,
            host_irk,
        };
        record.check()?;
        Ok(record)
    }
    fn check(&self) -> Check<()> {
        let k = &self.key;
        if k.identifier.len() != 36
            || !k
                .identifier
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b'-')
            || k.e_private_key.verifying_key() != k.e_public_key
            || !k.alt_irk().is_some_and(|a| a.len() == 16 && a != [0; 16])
            || self.host_irk == [0; 16]
            || self.phone == [0; 32]
        {
            return Err("无线身份未通过结构校验");
        }
        Ok(())
    }
    fn encode(&self) -> Check<Zeroizing<Vec<u8>>> {
        self.check()?;
        let key = Zeroizing::new(self.key.to_bytes());
        let mut b = Zeroizing::new(Vec::with_capacity(56 + key.len()));
        b.extend_from_slice(MAGIC);
        b.extend_from_slice(&self.phone);
        b.extend_from_slice(&self.host_irk);
        b.extend_from_slice(&key);
        Ok(b)
    }
    fn decode(raw: &[u8]) -> Check<Self> {
        if raw.len() <= 56 || raw.len() > MAX || raw.get(..8) != Some(MAGIC) {
            return Err("无线记录类型不符");
        }
        let key = RpPairingFile::from_bytes(&raw[56..]).map_err(|_| "无线身份解析失败")?;
        let record = Self {
            key,
            phone: raw[8..40].try_into().unwrap(),
            host_irk: raw[40..56].try_into().unwrap(),
        };
        record.check()?;
        Ok(record)
    }
    pub fn save(&self) -> Check<()> {
        let path = path()?;
        let sealed = dpapi(&self.encode()?, true)?;
        let test = Self::decode(&dpapi(&sealed, false)?)?;
        if test.phone != self.phone
            || test.key.e_public_key != self.key.e_public_key
            || test.host_irk != self.host_irk
        {
            return Err("存储前自检失败");
        }
        std::fs::create_dir_all(path.parent().ok_or("用户目录异常")?)
            .map_err(|_| "用户配置目录不可用")?;
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|_| "无线配对记录未创建，不会覆盖已有文件")?;
        f.write_all(&sealed)
            .and_then(|_| f.sync_all())
            .map_err(|_| "写入密文失败，需检查本次记录")?;
        drop(f);
        let back = Self::load()?;
        if back.phone != self.phone
            || back.key.e_public_key != self.key.e_public_key
            || back.key.alt_irk() != self.key.alt_irk()
        {
            return Err("磁盘密文复核失败");
        }
        Ok(())
    }
    pub fn load() -> Check<Self> {
        let mut bytes = Zeroizing::new(Vec::new());
        let file = path()?;
        let m = file.symlink_metadata().map_err(|_| "无可用配对记录")?;
        if !m.is_file() || !(1..=MAX as u64).contains(&m.len()) {
            return Err("配对文件类型或长度异常");
        }
        File::open(file)
            .map_err(|_| "未找到本用户的无线配对")?
            .take(MAX as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "读取无线记录失败")?;
        Self::decode(&dpapi(&bytes, false)?)
    }
}
#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    pub(crate) fn sample() -> Record {
        let mut key = RpPairingFile::generate("offline");
        key.alt_irk = Some(vec![7; 16]);
        Record {
            key,
            phone: [1; 32],
            host_irk: [2; 16],
        }
    }
    #[test]
    fn record_truncation_bad_key_and_usb_are_rejected() {
        let mut rec = sample();
        let mut plain = rec.encode().unwrap();
        for n in 0..=56 {
            assert!(Record::decode(&plain[..n]).is_err());
        }
        plain[..8].copy_from_slice(b"NCUSB01\0");
        assert!(Record::decode(&plain).is_err());
        rec.key.e_public_key = RpPairingFile::generate("other").e_public_key;
        assert!(rec.encode().is_err());
    }
    #[test]
    fn phone_binding() {
        assert_eq!(
            fingerprint("1234ABCD-1234567890ABCDEF"),
            fingerprint("1234abcd1234567890abcdef")
        );
        assert_ne!(
            fingerprint("1234ABCD-1234567890ABCDEF"),
            fingerprint("1234abcd1234567890abcdee")
        );
        assert!(fingerprint("phone").is_err());
    }
    #[test]
    fn roundtrip_fake_record_never_written() {
        let rec = sample();
        let plain = rec.encode().unwrap();
        let out = Record::decode(&plain).unwrap();
        assert_eq!(out.phone, rec.phone);
        assert_eq!(out.host_irk, rec.host_irk);
        assert!(out.key.e_public_key == rec.key.e_public_key);
        assert_eq!(out.key.alt_irk(), rec.key.alt_irk());
    }
    #[test]
    fn windows_user_seal_and_tamper() {
        let rec = sample();
        let plain = rec.encode().unwrap();
        let mut enc = dpapi(&plain, true).unwrap();
        assert!(!enc.windows(MAGIC.len()).any(|w| w == MAGIC));
        assert!(dpapi(&enc, false).unwrap().as_slice() == plain.as_slice());
        let i = enc.len() / 2;
        enc[i] ^= 1;
        assert!(dpapi(&enc, false).is_err());
    }
}
