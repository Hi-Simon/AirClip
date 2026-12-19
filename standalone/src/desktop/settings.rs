// SPDX-License-Identifier: GPL-2.0-only
//! 只持久化用户确认的网络指纹和两个选项。未启用时不创建任何目录。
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

const DOMAIN: &[u8] = b"NekoClip/Desktop/Preferences/1";
pub(super) const FILE: &str = "settings-v2.dpapi";
const OLD_FILE: &str = "settings.dpapi";
const FAIL: &str = "无法读取独立版设置，已停止同步。请核对当前 Windows 用户与数据目录";
const WRITE: &str = "保存设置失败。本次同步已停止，重开前请检查独立版数据目录";
const MAX: u64 = 2048;

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Settings {
    pub enabled: bool,
    pub files: bool,
    pub trusted: [u8; 32],
}
impl Settings {
    fn bytes(self) -> [u8; 38] {
        let mut b = [0u8; 38];
        b[..4].copy_from_slice(b"NCD2");
        b[4] = self.enabled as u8;
        b[5] = self.files as u8;
        b[6..].copy_from_slice(&self.trusted);
        b
    }
    fn parse(b: &[u8]) -> Check<Self> {
        if b.len() != 38 || !matches!(&b[..4], b"NCD1" | b"NCD2") || b[4] > 1 || b[5] > 1 {
            return Err(FAIL);
        }
        let mut value = Self {
            // 升级保留网络指纹和旧配对，不把旧版的单向 PDF 许可扩成自动发送文件。
            enabled: &b[..4] == b"NCD2" && b[4] == 1,
            files: &b[..4] == b"NCD2" && b[5] == 1,
            trusted: [0; 32],
        };
        value.trusted.copy_from_slice(&b[6..]);
        if value.enabled && value.trusted == [0; 32] {
            return Err(FAIL);
        }
        Ok(value)
    }
    pub fn load(dir: &Path) -> Check<Self> {
        if let Some(settings) = Self::load_one(dir, FILE)? {
            return Ok(settings);
        }
        // 即使旧文件内容异常，也不能从 0.8 的文件名继承自动发送权限。
        let mut settings = Self::load_one(dir, OLD_FILE)?.unwrap_or_default();
        settings.enabled = false;
        settings.files = false;
        Ok(settings)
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
        let data = vault::protect(bytes, false, DOMAIN).map_err(|_| FAIL)?;
        Self::parse(&data).map(Some)
    }
    pub fn save(self, dir: &Path) -> Check<()> {
        let cipher = vault::protect(&self.bytes(), true, DOMAIN).map_err(|_| WRITE)?;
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
        if Self::load(dir)? != self {
            return Err(WRITE);
        }
        Ok(())
    }
}
fn plain(m: &fs::Metadata) -> bool {
    m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
}
fn validate(path: &Path, create: bool) -> Check<()> {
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
    let mut path = unsafe {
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
    path.push(r"NekoClip\Desktop\v1");
    validate(&path, false)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preferences_are_strict_and_separate_from_pairing() {
        let active = Settings {
            enabled: true,
            files: true,
            trusted: [49; 32],
        };
        let mut b = active.bytes();
        assert_eq!(Settings::parse(&b), Ok(active));
        let mut old = b;
        old[3] = b'1';
        let migrated = Settings::parse(&old).unwrap();
        assert!(!migrated.enabled && !migrated.files && migrated.trusted == active.trusted);
        assert!(Settings::parse(&b[..37]).is_err());
        b[5] = 2;
        assert!(Settings::parse(&b).is_err());
        b[5] = 1;
        b[6..].fill(0);
        assert!(Settings::parse(&b).is_err());
        let enc = vault::protect(&active.bytes(), true, DOMAIN).unwrap();
        assert!(vault::protect(&enc, false, b"NekoClip/Desktop/Pair/1").is_err());
        assert!(vault::protect(&enc, false, crate::PAIR_STORE.0).is_err());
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
        let mut prefs = Settings {
            enabled: true,
            files: false,
            trusted: [31; 32],
        };
        validate(&path, true).unwrap();
        let old = path.join(OLD_FILE);
        let mut original = prefs.bytes();
        original[..4].copy_from_slice(b"NCD1");
        original[5] = 1;
        let protected = vault::protect(&original, true, DOMAIN).unwrap();
        fs::write(&old, &protected).unwrap();
        let safe = Settings::load(&path).unwrap();
        assert_eq!(safe.trusted, prefs.trusted);
        assert!(!safe.enabled && !safe.files);
        prefs.save(&path).unwrap();
        assert_eq!(fs::read(&old).unwrap(), protected.as_slice());
        fs::remove_file(old).unwrap();
        prefs.enabled = false;
        prefs.save(&path).unwrap();
        assert_eq!(Settings::load(&path), Ok(prefs));
        let file = path.join(FILE);
        let disk = fs::read(&file).unwrap();
        assert!(!disk.windows(32).any(|w| w == prefs.trusted));
        fs::write(&file, b"not-usable").unwrap();
        assert!(Settings::load(&path).is_err());
        fs::remove_file(file).unwrap();
        fs::remove_dir(&path).unwrap();
        fs::remove_dir(path.parent().unwrap()).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
