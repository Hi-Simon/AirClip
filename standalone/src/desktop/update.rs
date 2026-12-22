// SPDX-License-Identifier: GPL-2.0-only
//! 仅独立版使用。网络线程按次创建，托盘静置时只保留主窗口的一只低频计时器。
mod github;
mod install;
mod package;
pub(super) mod storage;
#[cfg(test)]
mod tests;

use std::{
    fmt,
    path::PathBuf,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};
use storage::{BUNDLE, HELPER, INCOMPLETE, Prefs, Root};

type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Error {
    Network,
    Source,
    Missing,
    Signature,
    Disk,
    Layout,
    Preferences,
    Busy,
    Probe,
    Recovery,
    Stopped,
}
impl From<std::io::Error> for Error {
    fn from(_: std::io::Error) -> Self {
        Self::Disk
    }
}
impl Error {
    fn message(self) -> &'static str {
        match self {
            Self::Network => "暂时无法访问 GitHub，请稍后重试",
            Self::Source => "GitHub 发布地址或版本标签不符合预期，已停止",
            Self::Missing => "最新发布中还没有对应的独立版更新包",
            Self::Signature => "签名、版本或文件摘要不匹配，已拒绝更新",
            Self::Disk => "请检查安装目录的写入权限、空闲空间和文件占用",
            Self::Layout => "请使用完整安装版或在本机固定磁盘解压完整独立版",
            Self::Preferences => "更新偏好无法读写，已暂停自动检查",
            Self::Busy => "另一个 AirClip 实例正在运行，已推迟更新",
            Self::Probe => "新版启动自检失败，已恢复旧版",
            Self::Recovery => "未能完全恢复旧版，请保留 .airclip-update 目录并重新安装独立版",
            Self::Stopped => "已推迟更新，配对和设置保留",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Version([u32; 3]);
impl Version {
    fn valid(self) -> bool {
        self.0 != [0; 3] && self.0.iter().all(|&part| part <= 999)
    }
    fn parse(s: &str) -> Option<Self> {
        let mut it = s.split('.');
        let mut v = Self([0; 3]);
        for part in &mut v.0 {
            let field = it.next()?;
            if field.len() > 3
                || (field.len() > 1 && field.starts_with('0'))
                || !field.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            *part = field.parse().ok()?;
        }
        (it.next().is_none() && v.valid()).then_some(v)
    }
    fn current() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).expect("独立版版本号")
    }
}
impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c] = self.0;
        write!(f, "{a}.{b}.{c}")
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |v| v.as_secs())
}

#[derive(Default)]
struct Runtime {
    prefs: Prefs,
    data: PathBuf,
    active: bool,
    ready: Option<Version>,
    message: String,
    problem: bool,
    initialized: bool,
}
static STATE: LazyLock<Mutex<Runtime>> = LazyLock::new(|| Mutex::new(Runtime::default()));
static EPOCH: AtomicU32 = AtomicU32::new(0);
unsafe extern "C" {
    fn nc_update_wake();
}

fn notify() {
    // SAFETY: 只给自己的窗口投递数字消息，无指针、剪贴板或网络数据。
    unsafe { nc_update_wake() }
}

impl Runtime {
    fn note(&mut self, text: impl Into<String>) {
        self.message = text.into();
        self.problem = false;
    }
    fn error(&mut self, error: Error) {
        self.note(error.message());
        self.problem = true;
    }
    fn bits(&self) -> u32 {
        u32::from(self.prefs.automatic)
            | u32::from(self.active) << 1
            | u32::from(self.ready.is_some()) << 2
            | u32::from(self.problem) << 3
    }
    fn install(&self, quiet: bool) -> Result<()> {
        if self.ready.is_none() || self.active || !storage::can_install(&self.data) {
            return Err(Error::Stopped);
        }
        let root = Root::current(false)?;
        let pkg = root.bundle(&package::public_key()?)?;
        if Some(pkg.version) != self.ready || pkg.version <= Version::current() {
            return Err(Error::Signature);
        }
        install::start(&root, quiet)
    }
    fn initialize(&mut self, quiet: bool, resumed: bool) -> Result<bool> {
        self.initialized = true;
        self.prefs.automatic = false;
        self.data = super::settings::location().map_err(|_| Error::Preferences)?;
        self.prefs = Prefs::load(&self.data).map_err(|_| Error::Preferences)?;
        self.note(if self.prefs.automatic {
            "每天自动检查，下载后下次启动安装"
        } else {
            "自动更新已关闭，可手动检查"
        });
        let root = Root::current(false)?;
        if root.work.is_dir() {
            let _ = storage::remove(&root.work.join(INCOMPLETE));
            let _ = storage::remove(&root.work.join(HELPER));
        }
        if root.blocked()?.is_some_and(|v| v > Version::current()) {
            self.error(Error::Probe);
            self.message = "上次更新未完成，已暂停该版本的自动重试".into();
            return Ok(false);
        }
        if !root.ready()? {
            if resumed {
                self.note(format!("已启动独立版 {}", Version::current()))
            }
            return Ok(false);
        }
        let pending = root.bundle(&package::public_key()?);
        let candidate = match pending {
            Ok(x) => x.version,
            Err(e) => {
                let _ = storage::remove(&root.work.join(BUNDLE));
                return Err(e);
            }
        };
        if candidate <= Version::current() {
            storage::remove(&root.work.join(BUNDLE))?;
            return Ok(false);
        }
        self.ready = Some(candidate);
        if !storage::can_install(&self.data) {
            self.note(format!(
                "已下载 {candidate}，映像记录未确认，请开启同步并解锁手机后再试"
            ));
        } else if self.prefs.automatic && !resumed {
            self.install(quiet)?;
            return Ok(true);
        } else {
            self.note(format!("{candidate} 已就绪，可重启安装"));
        }
        Ok(false)
    }
    fn toggle(&mut self) -> Result<()> {
        if self.data.as_os_str().is_empty() {
            return Err(Error::Preferences);
        }
        let prefs = Prefs {
            automatic: !self.prefs.automatic,
            due: 0,
        };
        prefs.save(&self.data).map_err(|_| Error::Preferences)?;
        self.prefs = prefs;
        EPOCH.fetch_add(1, Ordering::AcqRel);
        self.note(match (prefs.automatic, self.ready.is_some()) {
            (true, true) => "自动更新已开启，下次启动安装已下载的新版",
            (true, false) => "已开启每天自动检查和下载",
            (false, true) => "已停止自动安装，仍可手动重启更新",
            (false, false) => "自动更新已关闭，可手动检查",
        });
        Ok(())
    }
    fn begin(&mut self, manual: bool) -> Result<()> {
        if !self.initialized
            || self.active
            || self.ready.is_some()
            || (!manual && !self.prefs.due_now(now()))
        {
            return Ok(());
        }
        if self.data.as_os_str().is_empty() {
            return Err(Error::Preferences);
        }
        let root = Root::current(false)?;
        let epoch = EPOCH.load(Ordering::Acquire);
        std::thread::Builder::new()
            .name("airclip-update".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(|| check(root, manual, epoch))
                    .unwrap_or(Err(Error::Network));
                if let Ok(mut ui) = STATE.lock() {
                    ui.active = false;
                    if epoch == EPOCH.load(Ordering::Acquire) {
                        ui.finish(result);
                    }
                }
                notify();
            })?;
        self.active = true;
        self.note("正在从 GitHub 检查独立版更新…");
        Ok(())
    }
    fn finish(&mut self, result: Result<Option<Version>>) {
        self.prefs.checked(now(), result.is_ok());
        if self.prefs.save(&self.data).is_err() {
            self.prefs.automatic = false;
            self.error(Error::Preferences);
            return;
        }
        match result {
            Ok(None) => self.note("当前已是最新版"),
            Ok(Some(version)) => {
                self.ready = Some(version);
                let when = if self.prefs.automatic {
                    "下次启动自动安装"
                } else {
                    "点「重启安装」生效"
                };
                self.note(format!("{version} 已下载并验签，{when}"))
            }
            Err(e) => self.error(e),
        }
    }
}

fn check(root: Root, manual: bool, epoch: u32) -> Result<Option<Version>> {
    let cancelled = || EPOCH.load(Ordering::Acquire) != epoch;
    let release = github::latest()?;
    if cancelled() {
        return Err(Error::Stopped);
    }
    let current = Version::current();
    if release.version <= current {
        return Ok(None);
    }
    if !manual && root.blocked()? == Some(release.version) {
        return Err(Error::Probe);
    }
    if let Ok(mut ui) = STATE.lock()
        && !cancelled()
    {
        ui.note(format!("正在下载 {} 并验证签名…", release.version));
    }
    notify();
    root.stage(
        current,
        release.version,
        &package::public_key()?,
        |out| github::download(&release, out, cancelled),
        cancelled,
    )?;
    Ok(Some(release.version))
}

// 0 查询、1 自动、2 手动、3 切换。10/11 正常启动，12/13 升级后首次启动。
// 返回低四位为自动、工作中、待重启、错误，第五位表示已交给临时更新进程。
pub(super) extern "C" fn control(action: u32, buf: *mut u16, capacity: u32) -> u32 {
    std::panic::catch_unwind(|| {
        let Ok(mut ui) = STATE.lock() else { return 8 };
        let result = match action {
            10..=13 => match ui.initialize(action & 1 != 0, action >= 12) {
                Ok(true) => return 16,
                r => r.map(|_| ()),
            },
            1 | 2 => ui.begin(action == 2),
            3 if ui.initialized => ui.toggle(),
            _ => Ok(()),
        };
        if let Err(e) = result {
            ui.error(e)
        }
        if !buf.is_null() && (2..=512).contains(&capacity) {
            // SAFETY: 只在 UI 同步回调内写入调用方声明的 WCHAR 缓冲区，以 NUL 结束。
            let dest = unsafe { std::slice::from_raw_parts_mut(buf, capacity as usize) };
            let mut end = 0;
            for u in ui.message.encode_utf16().take(dest.len() - 1) {
                dest[end] = u;
                end += 1
            }
            dest[end] = 0;
        }
        ui.bits()
    })
    .unwrap_or(8)
}
pub(super) fn stop(restart: bool) {
    EPOCH.fetch_add(1, Ordering::AcqRel);
    if restart {
        let res = STATE
            .lock()
            .map_err(|_| Error::Busy)
            .and_then(|state| state.install(false));
        if let Err(e) = res {
            super::fail(e.message())
        }
    }
}
pub(super) fn apply(quiet: bool) {
    if let Err(e) = install::run(quiet)
        && (!quiet || e == Error::Recovery)
    {
        super::fail(e.message())
    }
}
pub(super) fn probe_code() -> i32 {
    install::probe_code(Version::current())
}
