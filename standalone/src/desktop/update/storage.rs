// SPDX-License-Identifier: GPL-2.0-only
//! 独立版的安装树与用户状态分开。更新许可和检查时间是唯一新增的用户设置。
use super::{
    super::settings,
    Error, Result, Version,
    package::{self, FILES, Member, Package},
};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Seek, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf, Prefix},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, GetDriveTypeW,
};

const MARKER: &str = "owner.ini";
const OWNER: &str = "[AirClip]\r\nUpdate=Desktop-v1\r\n";
pub(super) const DIR: &str = ".airclip-update";
pub(super) const HELPER: &str = "apply.exe";
pub(super) const BUNDLE: &str = "ready.nku";
pub(super) const INCOMPLETE: &str = "download.part";
pub(super) const FAILED: &str = "failed.version";
pub(super) const PREF: &str = "updates-v1.cfg";
pub(super) const DAY: u64 = 86400;
const RETRY: u64 = 7200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Prefs {
    pub automatic: bool,
    pub due: u64,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            automatic: true,
            due: 0,
        }
    }
}

impl Prefs {
    pub fn due_now(self, now: u64) -> bool {
        self.automatic && (self.due <= now || self.due > now.saturating_add(DAY))
    }
    pub fn checked(&mut self, now: u64, ok: bool) {
        self.due = now.saturating_add(if ok { DAY } else { RETRY });
    }
    pub fn load(dir: &Path) -> Result<Self> {
        let file = dir.join(PREF);
        if !regular(&file)? {
            return Ok(Self::default());
        }
        let data = small(&file)?;
        let (setting, due) = data.split_once(' ').ok_or(Error::Preferences)?;
        let automatic = match setting {
            "on" => true,
            "off" => false,
            _ => return Err(Error::Preferences),
        };
        Ok(Self {
            automatic,
            due: due.parse().map_err(|_| Error::Preferences)?,
        })
    }
    pub fn save(self, dir: &Path) -> Result<()> {
        settings::validate(dir, true).map_err(|_| Error::Preferences)?;
        let value = format!("{} {}", if self.automatic { "on" } else { "off" }, self.due);
        write_atomic(&dir.join(PREF), value.as_bytes())
    }
}

pub(in crate::desktop) fn can_install(data: &Path) -> bool {
    // 不启动设备会话，不改写回执。只允许不存在或本用户已确认的独立版回执。
    let path = data.join("wireless-ddi.pending");
    match regular(&path) {
        Ok(false) => true,
        Ok(true) => {
            let Ok(file) = locked(&path) else {
                return false;
            };
            let mut cipher = Vec::new();
            file.take(4097).read_to_end(&mut cipher).is_ok()
                && (1..=4096).contains(&cipher.len())
                && super::super::retained_image(&cipher)
        }
        Err(_) => false,
    }
}

fn safe(m: &fs::Metadata) -> bool {
    m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
}

pub(super) fn regular(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Ok(m) if m.is_file() && safe(&m) => Ok(true),
        _ => Err(Error::Disk),
    }
}

pub(super) fn remove(path: &Path) -> Result<()> {
    if regular(path)? {
        fs::remove_file(path)?
    }
    Ok(())
}

pub(super) fn create(path: &Path) -> Result<File> {
    Ok(OpenOptions::new()
        .create_new(true)
        .write(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?)
}

pub(super) fn locked(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || !safe(&meta) {
        return Err(Error::Disk);
    }
    Ok(file)
}

fn small(path: &Path) -> Result<String> {
    let mut data = String::new();
    locked(path)?.take(65).read_to_string(&mut data)?;
    if data.len() > 64 {
        return Err(Error::Disk);
    }
    Ok(data)
}

pub(super) fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    regular(path)?;
    let temp = path.with_extension("nc-tmp");
    remove(&temp)?;
    let mut file = create(&temp)?;
    file.write_all(data)?;
    file.sync_all()?;
    drop(file);
    fs::rename(temp, path)?;
    Ok(())
}

pub(super) fn fingerprint(file: &mut File) -> Result<Member> {
    let len = file.metadata()?.len();
    if !(1..=package::MAX).contains(&len) {
        return Err(Error::Disk);
    }
    Ok(Member {
        len,
        sha: package::hash(file, len)?,
    })
}

pub(super) fn checked(path: &Path, expected: Member) -> Result<File> {
    let mut file = locked(path)?;
    if fingerprint(&mut file)? != expected {
        return Err(Error::Signature);
    }
    Ok(file)
}

pub(super) fn copy(src: &Path, dst: &Path) -> Result<Member> {
    let mut input = locked(src)?;
    let mut out = create(dst)?;
    let len = input.metadata()?.len();
    if len == 0
        || len > package::MAX
        || std::io::copy(&mut Read::by_ref(&mut input).take(len), &mut out)? != len
    {
        return Err(Error::Disk);
    }
    out.sync_all()?;
    drop(out);
    input.rewind()?;
    let expected = fingerprint(&mut input)?;
    checked(dst, expected)?;
    Ok(expected)
}

fn directory(path: &Path) -> Result<()> {
    let m = path.symlink_metadata()?;
    if !m.is_dir() || !safe(&m) {
        return Err(Error::Disk);
    }
    Ok(())
}

// 有同名用户目录、未知文件、动态库或目录链接时绝不启动其内的副本。
fn validate_work(path: &Path) -> Result<()> {
    directory(path)?;
    if small(&path.join(MARKER))? != OWNER {
        return Err(Error::Layout);
    }
    for item in fs::read_dir(path)? {
        let item = item?;
        let name = item.file_name();
        let name = name.to_str().ok_or(Error::Layout)?;
        if !matches!(
            name,
            MARKER | HELPER | BUNDLE | INCOMPLETE | FAILED | "failed.nc-tmp"
        ) && !(0..FILES.len()).any(|i| name == format!("new-{i}") || name == format!("old-{i}"))
        {
            return Err(Error::Layout);
        }
        if !regular(&item.path())? {
            return Err(Error::Disk);
        }
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub(super) struct Root {
    pub base: PathBuf,
    pub work: PathBuf,
}

impl Root {
    pub fn current(worker: bool) -> Result<Self> {
        let exe = std::env::current_exe()?;
        let name = if worker { HELPER } else { FILES[0] };
        if exe.file_name().and_then(|s| s.to_str()) != Some(name) {
            return Err(Error::Layout);
        }
        let mut dir = exe.parent().ok_or(Error::Layout)?;
        if worker {
            if dir.file_name().and_then(|s| s.to_str()) != Some(DIR) {
                return Err(Error::Layout);
            }
            directory(dir)?;
            dir = dir.parent().ok_or(Error::Layout)?;
        }
        Self::at(dir)
    }
    pub fn at(dir: &Path) -> Result<Self> {
        let Some(Component::Prefix(p)) = dir.components().next() else {
            return Err(Error::Layout);
        };
        let (Prefix::Disk(d) | Prefix::VerbatimDisk(d)) = p.kind() else {
            return Err(Error::Layout);
        };
        let drive = [d as u16, b':' as u16, b'\\' as u16, 0];
        // SAFETY: 本机盘符的 NUL 结尾路径。拒绝 UNC、远程盘和移动卷。
        if !dir.is_absolute() || unsafe { GetDriveTypeW(drive.as_ptr()) } != 3 {
            return Err(Error::Layout);
        }
        for ancestor in dir.ancestors() {
            directory(ancestor)?
        }
        directory(&dir.join("licenses")).map_err(|_| Error::Layout)?;
        for name in FILES {
            if !regular(&dir.join(name))? {
                return Err(Error::Layout);
            }
        }
        let work = dir.join(DIR);
        match work.symlink_metadata() {
            Ok(meta) if meta.is_dir() && safe(&meta) => validate_work(&work)?,
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            _ => return Err(Error::Disk),
        }
        Ok(Self {
            base: dir.to_path_buf(),
            work,
        })
    }
    pub fn prepare(&self) -> Result<()> {
        match fs::create_dir(&self.work) {
            Ok(()) => {
                directory(&self.work)?;
                let mut marker = create(&self.work.join(MARKER))?;
                marker.write_all(OWNER.as_bytes())?;
                marker.sync_all()?;
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => (),
            _ => return Err(Error::Disk),
        }
        validate_work(&self.work)
    }
    pub fn ready(&self) -> Result<bool> {
        regular(&self.work.join(BUNDLE))
    }
    pub fn file(&self, n: usize) -> PathBuf {
        self.base.join(FILES[n])
    }
    pub fn next(&self, n: usize) -> PathBuf {
        self.work.join(format!("new-{n}"))
    }
    pub fn backup(&self, n: usize) -> PathBuf {
        self.work.join(format!("old-{n}"))
    }
    pub fn blocked(&self) -> Result<Option<Version>> {
        let path = self.work.join(FAILED);
        if !regular(&path)? {
            return Ok(None);
        }
        Version::parse(&small(&path)?).map(Some).ok_or(Error::Disk)
    }
    pub fn bundle(&self, key: &[u8]) -> Result<Package> {
        Package::verify(locked(&self.work.join(BUNDLE))?, key)
    }

    pub fn stage(
        &self,
        current: Version,
        release: Version,
        key: &[u8],
        fetch: impl FnOnce(&mut File) -> Result<()>,
        cancelled: impl Fn() -> bool,
    ) -> Result<()> {
        if release <= current {
            return Err(Error::Signature);
        }
        self.prepare()?;
        let part = self.work.join(INCOMPLETE);
        remove(&part)?;
        let result = (|| {
            let mut file = create(&part)?;
            fetch(&mut file)?;
            file.sync_all()?;
            drop(file);
            let verified = Package::verify(locked(&part)?, key)?;
            if verified.version != release {
                return Err(Error::Signature);
            }
            if cancelled() {
                return Err(Error::Stopped);
            }
            drop(verified);
            let target = self.work.join(BUNDLE);
            regular(&target)?;
            fs::rename(&part, target)?;
            remove(&self.work.join(FAILED))?;
            Ok(())
        })();
        if result.is_err() {
            let _ = remove(&part);
        }
        result
    }
}
