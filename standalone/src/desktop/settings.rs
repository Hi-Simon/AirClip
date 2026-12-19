// SPDX-License-Identifier: GPL-2.0-only
//! 只有明确同意的 Windows 网络配置才入库。名称仅用于菜单，永远不据其授权。
//! 同一个 Windows 用户的 DPAPI 保护设置；登录项由 Windows 自己保存。
use crate::{Check, vault};
use std::{
    ffi::OsString,
    fs::{self, OpenOptions},
    io::{ErrorKind, Read, Write},
    os::windows::{
        ffi::OsStringExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};
use windows_sys::Win32::{
    Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT},
    System::Com::CoTaskMemFree,
    UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath},
};

const DOMAIN: &[u8] = b"NekoClip/Desktop/Preferences/3";
const PRIOR_DOMAIN: &[u8] = b"NekoClip/Desktop/Preferences/1";
pub(super) const FILE: &str = "settings-v3.dpapi";
const PRIOR_FILE: &str = "settings-v2.dpapi";
const OLD_FILE: &str = "settings.dpapi";
const FAIL: &str = "无法读取独立版设置，已停止同步。请核对当前 Windows 用户与数据目录";
const WRITE: &str = "保存设置失败。本次同步已停止，重开前请检查独立版数据目录";
const MAX: u64 = 8192;
pub(super) const MAX_NETWORKS: usize = 32;
pub(super) type Key = [u8; 32];

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct Trusted {
    pub key: Key,
    pub label: String,
}
#[derive(Default, Clone, PartialEq, Eq, Debug)]
pub(super) struct Settings {
    pub enabled: bool,
    pub files: bool,
    pub paused: bool,
    pub networks: Vec<Trusted>,
}
fn label_ok(text: &str) -> bool {
    text.encode_utf16().count() <= 48 && !text.chars().any(|c| {
        c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}')
    })
}
impl Settings {
    pub fn allows(&self, hash: &Key) -> bool {
        *hash != [0; 32] && self.networks.iter().any(|n| n.key == *hash)
    }
    pub fn trust(&mut self, key: Key, name: &str) -> Check<()> {
        if key == [0; 32] {
            return Err("无法核对当前网络");
        }
        let name = if label_ok(name) { name.trim() } else { "" };
        if let Some(item) = self.networks.iter_mut().find(|x| x.key == key) {
            // 来自旧版的记录可能没有显示名。只有本次显式确认才保存。
            if !name.is_empty() {
                item.label = name.to_owned();
            }
            return Ok(());
        }
        if self.networks.len() >= MAX_NETWORKS {
            return Err("可信网络列表已满，请先移除不再使用的网络");
        }
        self.networks.push(Trusted {
            key,
            label: name.to_owned(),
        });
        Ok(())
    }
    fn bytes(&self) -> Check<Vec<u8>> {
        if self.networks.len() > MAX_NETWORKS
            || (self.enabled && self.networks.is_empty())
            || (self.paused && !self.enabled)
        {
            return Err(FAIL);
        }
        let mut out = Vec::with_capacity(8 + self.networks.len() * 56);
        out.extend_from_slice(b"NCD3");
        out.extend([
            self.enabled as u8,
            self.files as u8,
            self.paused as u8,
            self.networks.len() as u8,
        ]);
        for (index, n) in self.networks.iter().enumerate() {
            if n.key == [0; 32]
                || self.networks[..index].iter().any(|x| x.key == n.key)
                || !label_ok(&n.label)
            {
                return Err(FAIL);
            }
            out.extend(n.key);
            out.push(u8::try_from(n.label.len()).map_err(|_| FAIL)?);
            out.extend(n.label.as_bytes());
        }
        Ok(out)
    }
    fn parse(bytes: &[u8]) -> Check<Self> {
        if bytes.len() < 8
            || !bytes.starts_with(b"NCD3")
            || bytes[4..7].iter().any(|v| *v > 1)
            || bytes[7] as usize > MAX_NETWORKS
        {
            return Err(FAIL);
        }
        let mut active = Self {
            enabled: bytes[4] != 0,
            files: bytes[5] != 0,
            paused: bytes[6] != 0,
            networks: Vec::new(),
        };
        if active.enabled && bytes[7] == 0 || active.paused && !active.enabled {
            return Err(FAIL);
        }
        let mut rows = &bytes[8..];
        for _ in 0..bytes[7] {
            let key: Key = rows.get(..32).ok_or(FAIL)?.try_into().map_err(|_| FAIL)?;
            let len = *rows.get(32).ok_or(FAIL)? as usize;
            let name =
                std::str::from_utf8(rows.get(33..33 + len).ok_or(FAIL)?).map_err(|_| FAIL)?;
            if key == [0; 32] || active.allows(&key) || !label_ok(name) {
                return Err(FAIL);
            }
            active.networks.push(Trusted {
                key,
                label: name.to_owned(),
            });
            rows = &rows[33 + len..];
        }
        if !rows.is_empty() {
            return Err(FAIL);
        }
        Ok(active)
    }
    fn legacy(bytes: &[u8], previous: bool) -> Check<Self> {
        if bytes.len() != 38
            || !matches!(&bytes[..4], b"NCD1" | b"NCD2")
            || bytes[4] > 1
            || bytes[5] > 1
        {
            return Err(FAIL);
        }
        let allow = previous && bytes.starts_with(b"NCD2");
        let mut out = Self {
            enabled: allow && bytes[4] != 0,
            files: allow && bytes[5] != 0,
            ..Self::default()
        };
        let key: Key = bytes[6..].try_into().map_err(|_| FAIL)?;
        if key != [0; 32] {
            out.trust(key, "")?;
        } else if out.enabled {
            return Err(FAIL);
        }
        Ok(out)
    }
    pub fn load(dir: &Path) -> Check<Self> {
        if let Some(val) = Self::load_one(dir, FILE)? {
            return Ok(val);
        }
        if let Some(val) = Self::load_one(dir, PRIOR_FILE)? {
            return Ok(val);
        }
        Ok(Self::load_one(dir, OLD_FILE)?.unwrap_or_default())
    }
    fn load_one(dir: &Path, name: &str) -> Check<Option<Self>> {
        let file = dir.join(name);
        let mut src = match OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(file)
        {
            Ok(src) => src,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(FAIL),
        };
        let m = src.metadata().map_err(|_| FAIL)?;
        if !m.is_file() || !plain(&m) || !(1..=MAX).contains(&m.len()) {
            return Err(FAIL);
        }
        let mut encrypted = [0; MAX as usize];
        let bytes = &mut encrypted[..m.len() as usize];
        src.read_exact(bytes).map_err(|_| FAIL)?;
        let new = name == FILE;
        let data = vault::protect(bytes, false, if new { DOMAIN } else { PRIOR_DOMAIN })
            .map_err(|_| FAIL)?;
        if new {
            Self::parse(&data).map(Some)
        } else {
            Self::legacy(&data, name == PRIOR_FILE).map(Some)
        }
    }
    pub fn save(&self, dir: &Path) -> Check<()> {
        let cipher = vault::protect(&self.bytes()?, true, DOMAIN).map_err(|_| WRITE)?;
        if cipher.len() > MAX as usize {
            return Err(WRITE);
        }
        validate(dir, true)?;
        let tmp = dir.join(format!("settings-{}.new", std::process::id()));
        let mut dst = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp)
            .map_err(|_| WRITE)?;
        let result = dst.write_all(&cipher).and_then(|_| dst.sync_all());
        drop(dst);
        if result
            .and_then(|_| fs::rename(&tmp, dir.join(FILE)))
            .is_err()
        {
            let _ = fs::remove_file(tmp);
            return Err(WRITE);
        }
        if Self::load(dir)? != *self {
            return Err(WRITE);
        }
        Ok(())
    }
}
fn plain(m: &fs::Metadata) -> bool {
    m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
}
pub(super) fn validate(path: &Path, create: bool) -> Check<()> {
    // 逐层检查自己的子目录。父级为系统返回的当前用户已知文件夹。
    for p in path
        .ancestors()
        .take(3)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        if create
            && let Err(e) = fs::create_dir(p)
            && e.kind() != ErrorKind::AlreadyExists
        {
            return Err(WRITE);
        }
        match fs::symlink_metadata(p) {
            Ok(m) if m.is_dir() && plain(&m) => (),
            Err(e) if !create && e.kind() == ErrorKind::NotFound => (),
            _ => return Err(FAIL),
        }
    }
    Ok(())
}
pub(super) fn location() -> Check<PathBuf> {
    let mut ptr = std::ptr::null_mut();
    // SAFETY: SHGetKnownFolderPath 在成功时返回以 NUL 结尾的 COM 分配字符串。
    let path = unsafe {
        if SHGetKnownFolderPath(&FOLDERID_LocalAppData, 0, std::ptr::null_mut(), &mut ptr) < 0
            || ptr.is_null()
        {
            return Err(FAIL);
        }
        let mut len = 0;
        while len < 32767 && *ptr.add(len) != 0 {
            len += 1
        }
        let os = OsString::from_wide(std::slice::from_raw_parts(ptr, len));
        CoTaskMemFree(ptr.cast());
        if len == 0 || len >= 32767 {
            return Err(FAIL);
        }
        PathBuf::from(os)
    };
    if !path.is_absolute() {
        return Err(FAIL);
    }
    data_directory(&path)
}

// 旧版桌面数据原地复用，避免复制配对密钥或丢失待卸载回执。全新用户只创建 AirClip 目录。
fn data_directory(base: &Path) -> Check<PathBuf> {
    let current = base.join(r"AirClip\Desktop\v1");
    let legacy = base.join(r"NekoClip\Desktop\v1");
    for path in [&current, &legacy] {
        validate(path, false)?;
        match fs::symlink_metadata(path) {
            Ok(_) => return Ok(path.clone()),
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            _ => return Err(FAIL),
        }
    }
    Ok(current)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rename_keeps_an_existing_profile_and_never_copies_pairing_material() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("profile-test-{}", std::process::id()));
        fs::create_dir_all(base.parent().unwrap()).unwrap();
        fs::create_dir(&base).unwrap();
        let current = base.join(r"AirClip\Desktop\v1");
        let legacy = base.join(r"NekoClip\Desktop\v1");
        assert_eq!(data_directory(&base).unwrap(), current);
        assert!(!current.exists());
        fs::create_dir_all(&legacy).unwrap();
        fs::write(legacy.join("wireless-pair.v1"), b"synthetic").unwrap();
        assert_eq!(data_directory(&base).unwrap(), legacy);
        assert!(!current.exists());
        fs::create_dir_all(&current).unwrap();
        assert_eq!(data_directory(&base).unwrap(), current);
        assert!(!current.join("wireless-pair.v1").exists());
        fs::remove_dir(&current).unwrap();
        fs::write(&current, b"invalid").unwrap();
        assert!(data_directory(&base).is_err());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn preferences_are_strict_and_separate_from_pairing() {
        let mut p = Settings::default();
        p.trust([47; 32], "家庭 Wi-Fi 🌞").unwrap();
        p.trust([49; 32], "家庭 Wi-Fi 🌞").unwrap();
        p.trust([49; 32], "工作室").unwrap();
        assert_eq!(p.networks.len(), 2);
        p.enabled = true;
        p.files = true;
        p.paused = true;
        let b = p.bytes().unwrap();
        assert_eq!(Settings::parse(&b), Ok(p));
        for n in 0..b.len() {
            assert!(Settings::parse(&b[..n]).is_err());
        }
        let mut bad = b.clone();
        bad.push(0);
        assert!(Settings::parse(&bad).is_err());
        for i in [4, 5, 6, 7, 40, 41] {
            let mut bad = b.clone();
            bad[i] = 255;
            assert!(Settings::parse(&bad).is_err());
        }
        let mut bad = b.clone();
        let j = 41 + bad[40] as usize;
        bad[j..j + 32].fill(47);
        assert!(Settings::parse(&bad).is_err());
        bad[8..40].fill(0);
        assert!(Settings::parse(&bad).is_err());
        let enc = vault::protect(&b, true, DOMAIN).unwrap();
        for domain in [
            PRIOR_DOMAIN,
            b"NekoClip/Desktop/Pair/1",
            crate::PAIR_STORE.0,
        ] {
            assert!(vault::protect(&enc, false, domain).is_err());
        }
    }
    #[test]
    fn no_evicting_or_authorizing_by_name() {
        let mut p = Settings::default();
        for i in 1..=MAX_NETWORKS as u8 {
            p.trust([i; 32], &"测".repeat(48)).unwrap();
        }
        assert!(p.trust([44; 32], "同名网络").is_err());
        assert!(p.allows(&[1; 32]) && !p.allows(&[44; 32]));
        assert!(p.trust([0; 32], "").is_err());
        p.trust([1; 32], "\u{202e}伪装").unwrap();
        assert!(!p.networks[0].label.contains('\u{202e}'));
        assert_eq!(Settings::parse(&p.bytes().unwrap()), Ok(p));
    }
    #[test]
    fn save_disable_and_reject_corruption() {
        let dir = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join(format!("nc-local-check-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("Desktop/v1");
        assert_eq!(Settings::load(&path), Ok(Settings::default()));
        assert!(!path.exists());
        validate(&path, true).unwrap();
        let mut prior = [31u8; 38];
        prior[..6].copy_from_slice(b"NCD1\x01\x01");
        let legacy = path.join(OLD_FILE);
        fs::write(&legacy, vault::protect(&prior, true, PRIOR_DOMAIN).unwrap()).unwrap();
        let old = Settings::load(&path).unwrap();
        assert!(old.allows(&[31; 32]) && !old.enabled && !old.files);
        prior[3] = b'2';
        let prev = path.join(PRIOR_FILE);
        fs::write(&prev, vault::protect(&prior, true, PRIOR_DOMAIN).unwrap()).unwrap();
        let mut prefs = Settings::load(&path).unwrap();
        assert!(prefs.enabled && prefs.files && prefs.allows(&[31; 32]));
        prefs.trust([21; 32], "家里").unwrap();
        prefs.save(&path).unwrap();
        prefs.enabled = false;
        prefs.networks.clear();
        prefs.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), prefs);
        let file = path.join(FILE);
        fs::write(&file, b"not-usable").unwrap();
        // 损坏不能重新获得旧版授权。
        assert!(Settings::load(&path).is_err());
        for p in [file, prev, legacy] {
            fs::remove_file(p).unwrap();
        }
        fs::remove_dir(&path).unwrap();
        fs::remove_dir(path.parent().unwrap()).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
