// SPDX-License-Identifier: GPL-2.0-only
//! 只有验签通过且可以安全重启时，才临时运行当前桌面程序的一份副本。
//! 替换前先备份，主程序最后原子换名。新程序必须能初始化原生窗口并回报签名版本。
use super::{
    Error, Result, Version,
    package::{self, FILES, Package},
    storage::{self, BUNDLE, FAILED, HELPER, Root},
};
use std::{
    fs,
    io::ErrorKind,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, SetLastError},
        System::{
            Registry::{
                HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, KEY_WOW64_64KEY, REG_SZ,
                RegCloseKey, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
            },
            Threading::CreateMutexW,
        },
    },
    core::w,
};

const WAIT: Duration = Duration::from_secs(12);

struct Exclusive(HANDLE);
impl Exclusive {
    fn acquire() -> Result<Self> {
        let start = Instant::now();
        loop {
            // SAFETY: 和原生窗口使用相同的单实例名称，不获得互斥量所有权，只保留句柄。
            let exists = unsafe {
                SetLastError(0);
                let h = CreateMutexW(std::ptr::null(), 0, w!("Local\\NekoClip.Desktop.1"));
                if h.is_null() {
                    return Err(Error::Busy);
                }
                let exists = GetLastError() == ERROR_ALREADY_EXISTS;
                if !exists {
                    return Ok(Self(h));
                }
                CloseHandle(h);
                exists
            };
            if exists && start.elapsed() >= WAIT {
                return Err(Error::Busy);
            }
            thread::sleep(Duration::from_millis(45));
        }
    }
}
impl Drop for Exclusive {
    fn drop(&mut self) {
        // SAFETY: 本结构只拥有创建时的一个有效句柄。
        unsafe {
            CloseHandle(self.0);
        }
    }
}

fn command(path: &Path, dir: &Path) -> Command {
    let mut cmd = Command::new(path);
    cmd.current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd
}

pub(super) fn start(root: &Root, quiet: bool) -> Result<()> {
    let path = root.work.join(HELPER);
    storage::remove(&path)?;
    let old = storage::copy(&root.file(0), &path)?;
    let _freeze = storage::checked(&path, old)?;
    let arg = if quiet {
        "--apply-update-tray"
    } else {
        "--apply-update"
    };
    command(&path, &root.base).arg(arg).spawn()?;
    Ok(())
}

pub(super) fn probe_code(version: Version) -> i32 {
    let [a, b, c] = version.0;
    (0x4000_0000 | (a << 20) | (b << 10) | c) as i32
}

pub(super) fn probe(path: &Path, version: Version) -> Result<()> {
    let mut child = command(path, path.parent().ok_or(Error::Layout)?)
        .arg("--update-probe")
        .spawn()?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.code() == Some(probe_code(version)) {
                Ok(())
            } else {
                Err(Error::Probe)
            };
        }
        if start.elapsed() > WAIT {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::Probe);
        }
        thread::sleep(Duration::from_millis(30));
    }
}

fn discard(root: &Root, backups: bool) {
    for i in 0..FILES.len() {
        let _ = storage::remove(&root.next(i));
        if backups {
            let _ = storage::remove(&root.backup(i));
        }
    }
}

fn replace(src: &Path, dst: &Path) -> Result<()> {
    let start = Instant::now();
    loop {
        match fs::rename(src, dst) {
            Ok(()) => return Ok(()),
            Err(e)
                if (e.kind() == ErrorKind::PermissionDenied || e.raw_os_error() == Some(32))
                    && start.elapsed() < Duration::from_secs(2) =>
            {
                thread::sleep(Duration::from_millis(50))
            }
            _ => return Err(Error::Disk),
        }
    }
}

pub(super) fn transaction(
    root: &Root,
    pkg: &mut Package,
    healthy: impl FnOnce(&Path, Version) -> Result<()>,
) -> Result<()> {
    // 先准备整套文件并将备份落盘，空间不足、旧文件在用等错误不能损坏原件。
    // 中途异常断电时主 EXE 始终存在，保留可核对的备份及失败标记，不会每次启动死循环。
    // 已有的恢复副本可能属于一次中断的升级，禁止用新的尝试覆盖。
    for i in 0..FILES.len() {
        if storage::regular(&root.backup(i))? {
            return Err(Error::Recovery);
        }
    }
    discard(root, false);
    let mut previous = Vec::with_capacity(FILES.len());
    let mut changed = Vec::with_capacity(FILES.len());
    let result = (|| {
        pkg.extract(|i| storage::create(&root.next(i)))?;
        for i in 0..FILES.len() {
            previous.push(storage::copy(&root.file(i), &root.backup(i))?);
        }
        for i in (1..FILES.len()).chain(std::iter::once(0)) {
            storage::checked(&root.next(i), pkg.members[i])?;
            storage::checked(&root.file(i), previous[i])?;
            replace(&root.next(i), &root.file(i))?;
            changed.push(i);
        }
        // 不继承可写句柄。实际安装路径中的 EXE 全程保持不可写、不可替换。
        let _frozen = (0..FILES.len())
            .map(|i| storage::checked(&root.file(i), pkg.members[i]))
            .collect::<Result<Vec<_>>>()?;
        healthy(&root.file(0), pkg.version)
    })();
    let mut recovered = true;
    if result.is_err() {
        for i in changed.into_iter().rev() {
            if storage::checked(&root.backup(i), previous[i]).is_err()
                || replace(&root.backup(i), &root.file(i)).is_err()
                || storage::checked(&root.file(i), previous[i]).is_err()
            {
                recovered = false;
            }
        }
    }
    discard(root, recovered);
    if recovered {
        result
    } else {
        Err(Error::Recovery)
    }
}

// 只更新此目录对应的现有安装记录。解压版无记录，不写注册表。
fn record_version(root: &Root, version: Version) {
    use std::os::windows::ffi::OsStrExt;
    let mut key = std::ptr::null_mut();
    let mut location = vec![0u16; 512];
    let mut len = location.len() as u32 * 2;
    let mut kind = 0;
    let expected = root
        .base
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect::<Vec<_>>();
    let display = super::super::wide(&version.to_string());
    // SAFETY: 查询和写入的长度均为字节，包含结尾 NUL。句柄只打开现有的当前用户项。
    unsafe {
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\NekoClipDesktop"),
            0,
            KEY_QUERY_VALUE | KEY_SET_VALUE | KEY_WOW64_64KEY,
            &mut key,
        ) != 0
        {
            return;
        }
        if RegQueryValueExW(
            key,
            w!("InstallLocation"),
            std::ptr::null(),
            &mut kind,
            location.as_mut_ptr().cast(),
            &mut len,
        ) == 0
            && kind == REG_SZ
            && len as usize == expected.len() * 2
            && location.get(..expected.len()) == Some(expected.as_slice())
        {
            RegSetValueExW(
                key,
                w!("DisplayVersion"),
                0,
                REG_SZ,
                display.as_ptr().cast(),
                display.len() as u32 * 2,
            );
        }
        RegCloseKey(key);
    }
}

fn commit(root: &Root, data: &Path) -> Result<package::Member> {
    let mut pkg = root.bundle(&package::public_key()?)?;
    if pkg.version <= Version::current() || !storage::can_install(data) {
        return Err(Error::Stopped);
    }
    let fail = root.work.join(FAILED);
    storage::write_atomic(&fail, pkg.version.to_string().as_bytes())?;
    let v = pkg.version;
    let executable = pkg.members[0];
    let result = transaction(root, &mut pkg, probe);
    drop(pkg);
    let _ = storage::remove(&root.work.join(BUNDLE));
    result?;
    let _ = storage::remove(&fail);
    record_version(root, v);
    Ok(executable)
}

pub(super) fn run(quiet: bool) -> Result<()> {
    let root = Root::current(true)?;
    let guard = Exclusive::acquire()?;
    // 固定相对位置，拒绝任意安装目标、任意 PID 及旧版残留的更新程序。
    let helper = storage::fingerprint(&mut storage::locked(&root.work.join(HELPER))?)?;
    storage::checked(&root.file(0), helper)?;
    let data = super::super::settings::location().map_err(|_| Error::Preferences)?;
    let outcome = commit(&root, &data);
    if outcome == Err(Error::Recovery) {
        return Err(Error::Recovery);
    }
    let _freeze = storage::checked(&root.file(0), outcome.unwrap_or(helper))?;
    drop(guard);
    let flag = if quiet {
        "--after-update-tray"
    } else {
        "--after-update"
    };
    command(&root.file(0), &root.base).arg(flag).spawn()?;
    // 重启后的版本菜单汇报回滚。临时副本无需停留等待关闭提示框。
    Ok(())
}
