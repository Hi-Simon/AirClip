// SPDX-License-Identifier: GPL-2.0-only
//! 普通桌面适配器。这里只做窗口、网络授权及选项管理。
//! 两种入口都由 run::serve 建立会话并驱动同一个剪贴板引擎。
mod files;
mod settings;
mod update;

use crate::{
    Check, DATA, GetTokenInformation,
    gate::{self, Command, Network},
    ipc,
    lan::Lan,
    receipt::Receipt,
    run, vault,
};
use settings::Settings;
use sha2::{Digest, Sha256};
use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
};
use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
use windows_sys::w;

// 与原生主窗口共用实例锁。离线测试有自己的桌面入口和互斥量。
const DESKTOP_MUTEX: windows_sys::core::PCWSTR = w!("Local\\NekoClip.Desktop.1");

#[repr(C)]
#[derive(Clone, Copy)]
struct Route {
    index: u32,
    kind: u32,
    profile: [u8; 16],
    epoch: u64,
    label: [u16; 48],
}
impl Default for Route {
    fn default() -> Self {
        Self {
            index: 0,
            kind: 0,
            profile: [0; 16],
            epoch: 0,
            label: [0; 48],
        }
    }
}
const _: () = assert!(size_of::<Route>() == 128 && std::mem::offset_of!(Route, label) == 32);

type Action = extern "C" fn(u32, *const Route) -> u32;
type Software = extern "C" fn(u32, *mut u16, u32) -> u32;
type Known = extern "C" fn(u32, *mut u16, u32) -> u32;
unsafe extern "C" {
    fn nc_window(
        command: Action,
        version: *const u16,
        known: Known,
        quiet: u32,
        software: Software,
    ) -> i32;
    fn nc_route_epoch() -> u64;
    fn nc_status(text: *const u16, tone: u32);
    fn nc_done(pending: u32);
    fn nc_release_for_uninstall(callback: Action, mode: u32) -> u32;
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn fail(s: &str) {
    // SAFETY: 同步调用，Windows 不保留临时消息文本。
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            wide(s).as_ptr(),
            w!("AirClip · 独立版"),
            MB_OK | MB_ICONERROR,
        )
    };
}
fn status(text: &str, tone: &'static str, _action: &'static str) {
    let severity = match tone {
        "ok" => 1,
        "warn" => 2,
        "item" => 3,
        "locked" => 4,
        "upload" => 5,
        "verifying" => 6,
        _ => 0,
    };
    // SAFETY: nc_status 同步复制字符串，窗口只接收无正文的状态更新。
    unsafe { nc_status(wide(text).as_ptr(), severity) }
}

const INIT: u32 = 0;
const NETWORK: u32 = 1;
const ENABLE: u32 = 2;
const DISABLE: u32 = 3;
const FILES_ON: u32 = 4;
const FILES_OFF: u32 = 5;
const PAUSE: u32 = 6;
const RESUME: u32 = 7;
const RETRY: u32 = 8;
const TRUST: u32 = 9;
const QUIT: u32 = 10;
const SNAPSHOT: u32 = 11;
const IDLE: u32 = 12;
const FORGET_ALL: u32 = 13;
const UNPAIR: u32 = 14;
const FORGET_BASE: u32 = 0x100;
const FORGET_END: u32 = FORGET_BASE + settings::MAX_NETWORKS as u32 - 1;
const ERROR: u32 = 0x8000;
const ON: u32 = 1;
const FILES: u32 = 2;
const PAUSED: u32 = 4;
const ONLINE: u32 = 8;
const TRUSTED: u32 = 16;
const PAIRED: u32 = 32;
const HAS_RECEIPT: u32 = 64;
const UNPAIRING: u32 = 128;
const DOMAIN: &[u8] = b"NekoClip/Desktop/Pair/1";

fn retained_image(cipher: &[u8]) -> bool {
    vault::protect(cipher, false, DOMAIN).is_ok_and(|plain| Receipt::retained(&plain))
}

fn upgrade_safe() -> bool {
    DATA.get()
        .is_some_and(|data| update::storage::can_install(data))
}

static EPOCH: AtomicU64 = AtomicU64::new(0);
fn permitted() -> bool {
    let trusted = EPOCH.load(Ordering::Acquire);
    // SAFETY: 只读 C++ 网络通知线程更新的无锁计数器。
    trusted != 0 && trusted == unsafe { nc_route_epoch() }
}
fn digest(route: Route) -> Option<[u8; 32]> {
    if route.index == 0
        || route.profile == [0; 16]
        || !(1..=3).contains(&route.kind)
        || route.epoch == 0
    {
        return None;
    }
    let mut hash = Sha256::new();
    hash.update(b"NekoClip/Desktop/Network/1");
    hash.update(route.profile);
    Some(hash.finalize().into())
}
#[derive(Clone, Copy, Default)]
struct Current {
    network: Network,
    hash: [u8; 32],
    epoch: u64,
}
impl Current {
    fn resolve(route: Route) -> Option<Self> {
        let hash = digest(route)?;
        let lan = Lan::choose(route.index).ok()?;
        let network = Network::local(lan);
        // SAFETY: 用户确认后再次检查路由是否变化。遇到多张网卡共享地址时拒绝。
        if route.epoch != unsafe { nc_route_epoch() } {
            return None;
        }
        Some(Self {
            network,
            hash,
            epoch: route.epoch,
        })
    }
    fn trusted(self, prefs: &Settings) -> bool {
        self.epoch != 0 && prefs.allows(&self.hash)
    }
}
#[derive(Default)]
struct Window {
    prefs: Settings,
    label: String,
    route: Current,
}
fn paired() -> bool {
    vault::path().is_ok_and(|p| p.is_file())
}
impl Window {
    fn flags(&self) -> u32 {
        let mut flags = (self.prefs.networks.len() as u32) << 16;
        if self.prefs.enabled {
            flags |= ON
        }
        if self.prefs.files {
            flags |= FILES
        }
        if self.prefs.paused {
            flags |= PAUSED
        }
        if self.route.epoch != 0 {
            flags |= ONLINE
        }
        if self.route.trusted(&self.prefs) {
            flags |= TRUSTED
        }
        if paired() {
            flags |= PAIRED
        }
        if Receipt::vacant().is_err() {
            flags |= HAS_RECEIPT;
        }
        if gate::plan().unlink {
            flags |= UNPAIRING;
        }
        flags
    }
    fn options(&self, action: u32) -> Check<Settings> {
        let mut next = self.prefs.clone();
        match action {
            ENABLE | TRUST => {
                if self.route.epoch == 0 || self.route.hash == [0; 32] {
                    return Err("请先连接可用的家庭局域网");
                }
                if action == ENABLE {
                    next.enabled = true;
                    next.paused = false;
                }
                next.trust(self.route.hash, &self.label)?;
            }
            DISABLE | UNPAIR => {
                next.enabled = false;
                next.paused = false;
            }
            PAUSE | RESUME if next.enabled => next.paused = action == PAUSE,
            FORGET_ALL => next.networks.clear(),
            FORGET_BASE..=FORGET_END => {
                let index = (action - FORGET_BASE) as usize;
                if index >= next.networks.len() {
                    return Err("未找到该网络，请重新打开列表");
                }
                next.networks.remove(index);
            }
            FILES_ON if next.enabled => next.files = true,
            FILES_OFF => next.files = false,
            RETRY | NETWORK | INIT => (),
            _ => return Err("操作不可用"),
        }
        if next.networks.is_empty() {
            next.enabled = false;
            next.paused = false;
        }
        Ok(next)
    }
    fn apply(&mut self, action: u32, route: Route) -> Check<()> {
        let data = DATA.get().ok_or("目录未就绪")?;
        if action == INIT {
            self.prefs = Settings::load(data)?;
            // 上次没有完成配对时，下次启动不自动向局域网广播新的配对入口。
            if !paired() {
                self.prefs.enabled = false;
                self.prefs.paused = false;
            }
        }
        let size = route
            .label
            .iter()
            .position(|x| *x == 0)
            .unwrap_or(route.label.len());
        self.label = String::from_utf16(&route.label[..size]).unwrap_or_default();
        self.apply_resolved(action, Current::resolve(route).unwrap_or_default())
    }
    fn apply_resolved(&mut self, action: u32, current: Current) -> Check<()> {
        let data = DATA.get().ok_or("设置目录不可用")?;
        if gate::plan().unlink && action != NETWORK {
            return Err("正在解除配对，请等待操作完成");
        }
        if action == UNPAIR && !paired() {
            return Err("当前没有可解除的本机配对");
        }
        if action != NETWORK || current.hash != self.route.hash {
            ipc::invalidate_status();
        }
        self.route = current;
        let result = self.options(action).and_then(|next| {
            if next == self.prefs {
                return Ok(());
            }
            // 撤回权限先于落盘生效，即使存储阻塞，也不能继续使用旧会话。
            if !next.enabled || !self.route.trusted(&next) {
                gate::apply(Command::Config(false));
            } else if next.paused || (!next.files && self.prefs.files) {
                gate::apply(Command::Pause(true));
            }
            if let Err(e) = next.save(data) {
                self.prefs.enabled = false;
                self.prefs.paused = false;
                return Err(e);
            }
            self.prefs = next;
            Ok(())
        });
        let trusted = self.route.trusted(&self.prefs);
        let epoch = if trusted { self.route.epoch } else { 0 };
        let enroll = result.is_ok() && trusted && matches!(action, ENABLE | RETRY) && !paired();
        gate::configure(enroll, |p| {
            let old = *p;
            let previous = EPOCH.swap(epoch, Ordering::AcqRel);
            p.configured = true;
            p.enabled = self.prefs.enabled;
            p.unlink = match action {
                UNPAIR => result.is_ok() && !p.enabled,
                NETWORK => old.unlink && previous == epoch && old.network == self.route.network,
                _ => false,
            };
            p.paused = self.prefs.paused && self.prefs.enabled;
            p.files = self.prefs.files && self.prefs.enabled;
            p.network = if trusted {
                self.route.network
            } else {
                Network::default()
            };
            if old == *p && previous == epoch && !matches!(action, RETRY | TRUST) {
                return false;
            }
            p.generation = p.generation.wrapping_add(1);
            true
        });
        result
    }
}

static UI: Mutex<Option<Window>> = Mutex::new(None);
// 仅在本机打开管理菜单时提供显示名。网络 ID、配对身份和正文不经此接口。
extern "C" fn known(index: u32, buffer: *mut u16, capacity: u32) -> u32 {
    if buffer.is_null() || capacity < 49 {
        return 0;
    }
    let Ok(guard) = UI.lock() else {
        return 0;
    };
    let Some(ui) = guard.as_ref() else {
        return 0;
    };
    let Some(item) = ui.prefs.networks.get(index as usize) else {
        return 0;
    };
    let mut label = [0u16; 49];
    for (dst, ch) in label[..48].iter_mut().zip(item.label.encode_utf16()) {
        *dst = ch;
    }
    // SAFETY: nc_window 只在主线程传入足够长、可写的栈上缓冲区。
    unsafe { std::ptr::copy_nonoverlapping(label.as_ptr(), buffer, label.len()) };
    if ui.route.epoch != 0 && item.key == ui.route.hash {
        2
    } else {
        1
    }
}
static WORKER: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);
fn start() -> Check<()> {
    // 在 C++ 已取得单实例句柄之后才装载设置和创建共享引擎。
    DATA.set(settings::location()?)
        .map_err(|_| "数据目录重复初始化")?;
    vault::DESKTOP_DOMAIN
        .set(DOMAIN)
        .map_err(|_| "重复的桌面入口")?;
    if !ipc::install(ipc::LocalHost {
        status,
        permitted,
        start_files: files::start,
        stop_files: files::stop,
    }) {
        return Err("独立版授权初始化失败");
    }
    gate::init(Network::default());
    Ok(())
}
static RESTING: AtomicBool = AtomicBool::new(false);
fn worker(reap: bool) -> Check<()> {
    let mut slot = WORKER.lock().map_err(|_| "同步线程状态异常")?;
    if reap
        && RESTING.swap(false, Ordering::AcqRel)
        && let Some(h) = slot.take()
    {
        let _ = h.join();
    }
    if slot.is_some() {
        return Ok(());
    }
    let plan = gate::plan();
    if plan.exit {
        // SAFETY: 当前没有工作线程，直接通知窗口结束本次消息循环。
        unsafe { nc_done(u32::from(!upgrade_safe())) }
        return Ok(());
    }
    if !plan.unlink && (!permitted() || !plan.enabled || plan.paused) {
        return Ok(());
    }
    let engine = thread::Builder::new()
        .name("airclip-core".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(|| {
            let result = std::panic::catch_unwind(run::serve);
            files::stop();
            let reason = match result {
                Ok(true) => {
                    RESTING.store(true, Ordering::Release);
                    3
                }
                Ok(false) if gate::plan().exit => u32::from(!upgrade_safe()),
                _ => 2,
            };
            // SAFETY: 只投递数字状态。窗口在主线程销毁。
            unsafe { nc_done(reason) }
        })
        .map_err(|_| "无法启动同步线程")?;
    *slot = Some(engine);
    Ok(())
}
fn command(action: u32, route: Route) -> Check<u32> {
    let mut state = UI.lock().map_err(|_| "窗口状态异常")?;
    if action == INIT {
        start()?;
        *state = Some(Window::default());
    }
    let window = state.as_mut().ok_or("窗口未初始化")?;
    if action == SNAPSHOT || action == IDLE {
        if action == IDLE {
            worker(true)?;
        }
        return Ok(window.flags());
    }
    if action == QUIT {
        gate::quit();
        worker(false)?;
        return Ok(0);
    }
    let outcome = window.apply(action, route);
    if action != INIT || outcome.is_ok() {
        worker(false)?;
    }
    if let Err(error) = outcome {
        if action == INIT {
            return Err(error);
        }
        status(error, "warn", "");
        return Ok(window.flags() | ERROR);
    }
    Ok(window.flags())
}
extern "C" fn invoke(action: u32, route: *const Route) -> u32 {
    // SAFETY: 仅供 nc_window 同步调用，参数指向当前消息栈上的 Route。
    let input = unsafe { route.as_ref() }.copied().unwrap_or_default();
    match std::panic::catch_unwind(|| command(action, input)) {
        Ok(Ok(flags)) => flags,
        result => {
            fail(
                result
                    .ok()
                    .and_then(|v| v.err())
                    .unwrap_or("无法安全初始化独立版"),
            );
            ERROR
        }
    }
}
fn ordinary() -> bool {
    [20, 29].into_iter().all(|kind| {
        let (mut value, mut len) = (1, 0);
        // SAFETY: Windows TokenElevation、TokenIsAppContainer 都返回 DWORD。
        unsafe {
            GetTokenInformation(-4, kind, &mut value, 4, &mut len) != 0 && len == 4 && value == 0
        }
    })
}
// 可与日常实例并行测量同一发行版的托盘与会话通知。该入口没有 DATA、IPC、授权或同步工作线程。
extern "C" fn tray_check(action: u32, route: *const Route) -> u32 {
    if action == QUIT {
        // SAFETY: 本进程没有工作线程，只给自己的诊断窗口投递完成事件。
        unsafe { nc_done(0) };
        return 0;
    }
    if !matches!(action, INIT | NETWORK | SNAPSHOT) {
        return ERROR;
    }
    // SAFETY: 与 invoke 相同，只在同步消息调用中读取。
    let current = unsafe { route.as_ref() }
        .copied()
        .and_then(Current::resolve);
    if current.is_some() { ONLINE } else { 0 }
}
// 从卸载程序进入时，不初始化剪贴板、配对广播、更新线程或普通同步引擎。
const RELEASED: u32 = 42;
extern "C" fn uninstall_step(step: u32, route: *const Route) -> u32 {
    std::panic::catch_unwind(|| {
        if step == 0 {
            return if Receipt::vacant().is_ok() {
                RELEASED
            } else {
                1
            };
        }
        // SAFETY: 仅由 nc_release_for_uninstall 同步调用，Route 持续到回调返回。
        let input = unsafe { route.as_ref() }.copied().unwrap_or_default();
        let Some(current) = Current::resolve(input) else {
            return 0;
        };
        let trusted = || {
            let Some(dir) = DATA.get() else {
                return false;
            };
            Settings::load(dir).is_ok_and(|prefs| current.trusted(&prefs))
        };
        if step != 1 || !trusted() {
            return 0;
        }
        // 无线认证与映像复核使用和正常同步相同的栈预算。只在卸载确实需要连手机时创建。
        let finished = thread::Builder::new()
            .name("airclip-release".into())
            .stack_size(16 * 1024 * 1024)
            .spawn(move || {
                run::retention::release(
                    run::retention::Release::Uninstall,
                    current.network.lan(),
                    || {
                        // SAFETY: 对卸载期间的本机网络变更计数作只读检查。
                        current.epoch == unsafe { nc_route_epoch() } && crate::interactive().is_ok()
                    },
                )
            })
            .is_ok_and(|handle| matches!(handle.join(), Ok(Ok(()))));
        if finished { RELEASED } else { 0 }
    })
    .unwrap_or(0)
}

fn uninstall(mode: u32) -> ! {
    let dir = settings::location();
    if !ordinary()
        || dir.is_err()
        || DATA.set(dir.unwrap_or_default()).is_err()
        || vault::DESKTOP_DOMAIN.set(DOMAIN).is_err()
    {
        std::process::exit(1);
    }
    // SAFETY: 本线程上同步完成身份核对与回调，返回后不留任何设备连接。
    let rc = unsafe { nc_release_for_uninstall(uninstall_step, mode) };
    std::process::exit(rc as i32)
}

pub fn desktop_main() {
    std::panic::set_hook(Box::new(|_| {}));
    let mut args = std::env::args_os().skip(1);
    let arg = args.next();
    let extra = args.next().is_some();
    if !extra {
        match arg.as_deref().and_then(|s| s.to_str()) {
            Some("--release-for-uninstall") => uninstall(0),
            Some("--release-for-uninstall-quiet") => uninstall(1),
            Some("--uninstall") => uninstall(2),
            _ => {}
        }
    }
    if !ordinary() || extra {
        fail("请以普通 Windows 用户启动 AirClip.exe。");
        return;
    }
    let mode = match arg.as_deref().map(|s| s.to_str()) {
        None => 0,
        Some(Some("--tray")) => 1,
        Some(Some("--check-tray")) => 2,
        Some(Some("--update-probe")) => 3,
        Some(Some("--after-update")) => 4,
        Some(Some("--after-update-tray")) => 5,
        Some(Some("--apply-update")) => return update::apply(false),
        Some(Some("--apply-update-tray")) => return update::apply(true),
        _ => return fail("可选启动参数为 --tray 或 --check-tray。"),
    };
    let diagnose = matches!(mode, 2 | 3);
    // SAFETY: 窗口在本线程内运行消息循环。只传入固定回调，关窗后不再回调。
    let rc = unsafe {
        nc_window(
            if diagnose { tray_check } else { invoke },
            wide(env!("CARGO_PKG_VERSION")).as_ptr(),
            known,
            mode,
            update::control,
        )
    };
    if mode == 3 {
        std::process::exit(if rc == 0 { update::probe_code() } else { 1 });
    }
    if let Ok(mut worker) = WORKER.lock()
        && let Some(handle) = worker.take()
    {
        gate::quit();
        let _ = handle.join();
    }
    if !diagnose {
        update::stop(rc == 2 && upgrade_safe());
    }
    if !matches!(rc, 0 | 2) {
        fail("创建窗口或网络监控失败，请重新启动独立版。")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn update_helper_checks_only_the_isolated_receipt() {
        let Some(pid) = std::env::var("AIRCLIP_TEST_RECEIPT_PARENT")
            .ok()
            .and_then(|value| value.parse::<u32>().ok())
        else {
            return;
        };
        let dir = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join(format!("nc-gate-{pid}"))
            .join("Desktop/v1");
        assert!(DATA.get().is_none() && vault::DESKTOP_DOMAIN.get().is_none());
        assert!(dir.join("wireless-ddi.pending").is_file());
        assert!(update::storage::can_install(&dir));
        assert!(DATA.get().is_none() && vault::DESKTOP_DOMAIN.get().is_none());
    }

    #[test]
    fn offline_window_switches() {
        // 单独进程，使一次性初始化的 gate 和 IPC 不会污染插件回放。
        if std::env::var_os("NC_LOCAL_SWITCHES").is_none() {
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "desktop::tests::offline_window_switches",
                    "--nocapture",
                ])
                .env("NC_LOCAL_SWITCHES", "1")
                .status()
                .unwrap();
            assert!(child.success());
            return;
        }
        let scratch = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join(format!("nc-gate-{}", std::process::id()));
        std::fs::create_dir(&scratch).unwrap();
        let dir = scratch.join("Desktop/v1");
        DATA.set(dir.clone()).unwrap();
        vault::DESKTOP_DOMAIN.set(DOMAIN).unwrap();
        gate::init(Network::default());
        assert!(ipc::install(ipc::LocalHost {
            status: |_, _, _| {},
            permitted,
            start_files: || panic!(),
            stop_files: || {}
        }));
        let mut window = Window::default();
        // 故意不给任何句柄或 IP，只验证路由版本、工作线程和偏好保存，禁止配对与正文请求。
        let route = Current {
            network: Network::default(),
            hash: [9; 32],
            epoch: unsafe { nc_route_epoch() },
        };
        worker(false).unwrap();
        assert!(WORKER.lock().unwrap().is_none());
        for i in 0..50 {
            window.apply_resolved(ENABLE, route).unwrap();
            if i == 0 {
                let config = gate::plan();
                assert!(gate::begin(config).is_some());
                assert!(gate::take_enrollment(config));
                assert!(!gate::take_enrollment(config));
                gate::cancel_active();
                window.apply_resolved(RETRY, route).unwrap();
                window.apply_resolved(NETWORK, Current::default()).unwrap();
                window.apply_resolved(NETWORK, route).unwrap();
                let returned = gate::plan();
                assert!(gate::begin(returned).is_some());
                assert!(!gate::take_enrollment(returned));
                gate::cancel_active();
            }
            worker(false).unwrap();
            assert!(WORKER.lock().unwrap().is_some());
            assert!(gate::plan().enabled && permitted());
            window.apply_resolved(FILES_ON, route).unwrap();
            assert!(gate::plan().files);
            window.apply_resolved(PAUSE, route).unwrap();
            assert!(gate::plan().paused);
            let mut unknown = route;
            unknown.hash[0] = 6;
            window.apply_resolved(NETWORK, unknown).unwrap();
            assert!(!permitted() && !gate::current());
            if i == 0 {
                assert!(Settings::load(&dir).unwrap().paused);
                window.label = "同一显示名".to_owned();
                window.apply_resolved(TRUST, unknown).unwrap();
                assert!(permitted() && gate::plan().paused);
                window.apply_resolved(NETWORK, route).unwrap();
                assert!(permitted() && gate::plan().paused);
                window.apply_resolved(NETWORK, unknown).unwrap();
                assert!(permitted() && gate::plan().paused);
                assert_eq!(Settings::load(&dir).unwrap().networks.len(), 2);
                window.apply_resolved(FORGET_BASE + 1, unknown).unwrap();
                assert!(!permitted() && gate::plan().paused);
                assert_eq!(Settings::load(&dir).unwrap().networks.len(), 1);
            }
            window.apply_resolved(RESUME, route).unwrap();
            assert!(!gate::plan().paused && permitted());
            window.apply_resolved(DISABLE, route).unwrap();
            assert!(!gate::plan().enabled && !gate::plan().files);
            let limit = std::time::Instant::now() + std::time::Duration::from_secs(3);
            while !RESTING.load(Ordering::Acquire) {
                assert!(std::time::Instant::now() < limit, "第 {i} 轮未释放");
                thread::sleep(std::time::Duration::from_millis(2));
            }
            worker(true).unwrap();
            assert!(WORKER.lock().unwrap().is_none());
            assert!(!Settings::load(&dir).unwrap().enabled);
            assert!(Receipt::vacant().is_ok() && vault::vacant().is_ok());
        }
        // 独立临时目录内走实际 DPAPI 与原子提交，绝不连接任何地址。
        use crate::binding::Scope;
        let a = Scope::fixture(10, 17);
        let b = Scope::fixture(11, 17);
        let other = Scope::fixture(11, 18);
        for ticket in [None, Some([42; 32])] {
            let pending = Receipt::reserve_for(a, ticket, true).unwrap();
            assert!(Receipt::reserve_for(a, ticket, true).is_err());
            assert!(pending.validate().is_ok());
            assert!(!upgrade_safe());
            assert!(!pending.reusable(a, true) && !pending.reusable(b, true));
            assert_eq!(pending.release_rights(b, None, true), Ok(false));
            assert_eq!(pending.release_rights(a, None, true), Ok(false));
            let ready = pending.confirm().unwrap();
            assert!(pending.validate().is_err() && pending.clear().is_err());
            assert!(ready.validate().is_ok() && ready.confirm().is_err());
            assert!(upgrade_safe() && ready.desktop_owner(b) && !ready.desktop_owner(other));
            let path = dir.join("wireless-ddi.pending");
            let sealed = std::fs::read(&path).unwrap();
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "desktop::tests::update_helper_checks_only_the_isolated_receipt",
                ])
                .env(
                    "AIRCLIP_TEST_RECEIPT_PARENT",
                    std::process::id().to_string(),
                )
                .status()
                .unwrap();
            assert!(child.success());
            let mut corrupted = sealed.clone();
            *corrupted.last_mut().unwrap() ^= 1;
            assert!(!retained_image(&corrupted));
            let plain = vault::protect(&sealed, false, DOMAIN).unwrap();
            let plugin = vault::protect(&plain, true, crate::PAIR_STORE.0).unwrap();
            assert!(!retained_image(&plugin));
            for action in [ENABLE, PAUSE, RESUME, DISABLE] {
                window.apply_resolved(action, route).unwrap();
                if matches!(action, PAUSE | DISABLE) {
                    worker(true).unwrap();
                    assert!(WORKER.lock().unwrap().is_none());
                    assert!(run::serve());
                }
                assert_eq!(std::fs::read(&path).unwrap(), sealed);
            }
            assert!(window.apply_resolved(UNPAIR, route).is_err());
            assert!(ready.validate().is_ok());
            assert!(
                ready.reusable(b, true)
                    && !ready.reusable(b, false)
                    && !ready.reusable(other, true)
            );
            assert_eq!(ready.release_rights(b, Some(ready), true), Ok(true));
            assert!(ready.release_rights(b, Some(pending), true).is_err());
            assert!(ready.release_rights(other, Some(ready), true).is_err());
            assert!(ready.release_rights(a, None, false).is_err());
            ready.clear().unwrap();
            let prior = Receipt::reserve_for(a, ticket, false).unwrap();
            assert!(!prior.reusable(b, true) && !prior.reusable(b, false));
            assert!(!upgrade_safe());
            assert!(prior.release_rights(b, Some(prior), true).is_err());
            prior.clear().unwrap();
        }
        run::retention::offline_release_checks(a);
        vault::tests::sample().save().unwrap();
        window.apply_resolved(ENABLE, route).unwrap();
        window.apply_resolved(UNPAIR, route).unwrap();
        assert!(gate::plan().unlink && !gate::plan().eligible());
        assert!(!Settings::load(&dir).unwrap().enabled);
        assert!(window.apply_resolved(ENABLE, route).is_err());
        window.apply_resolved(NETWORK, Current::default()).unwrap();
        assert!(!gate::plan().unlink && paired());
        std::fs::remove_file(vault::path().unwrap()).unwrap();
        assert!(window.apply_resolved(FORGET_END, route).is_err());
        window.apply_resolved(FORGET_ALL, route).unwrap();
        assert!(!permitted() && !gate::plan().enabled);
        assert!(Settings::load(&dir).unwrap().networks.is_empty());
        let ready = Receipt::reserve_for(a, None, true)
            .unwrap()
            .confirm()
            .unwrap();
        gate::quit();
        worker(false).unwrap();
        assert!(!run::serve());
        assert!(upgrade_safe() && ready.validate().is_ok());
        ready.clear().unwrap();
        std::fs::remove_file(dir.join(settings::FILE)).unwrap();
        std::fs::remove_dir(&dir).unwrap();
        std::fs::remove_dir(dir.parent().unwrap()).unwrap();
        std::fs::remove_dir(scratch).unwrap();
    }
    #[test]
    fn explicit_confirmation_cannot_roam_to_another_network() {
        let mut ui = Window::default();
        assert!(ui.options(ENABLE).is_err());
        assert!(ui.options(FILES_ON).is_err());
        let mut route = Route {
            index: 2,
            kind: 1,
            profile: [3; 16],
            epoch: 5,
            ..Route::default()
        };
        ui.route = Current {
            hash: digest(route).unwrap(),
            epoch: 5,
            ..Current::default()
        };
        assert!(!ui.route.trusted(&ui.prefs));
        ui.prefs = ui.options(ENABLE).unwrap();
        assert!(ui.prefs.enabled && !ui.prefs.files && ui.route.trusted(&ui.prefs));
        route.index = 7;
        route.epoch = 9;
        assert_eq!(digest(route), Some(ui.prefs.networks[0].key));
        route.profile[0] = 4;
        ui.route.hash = digest(route).unwrap();
        assert!(!ui.route.trusted(&ui.prefs));
        assert_eq!(ui.options(NETWORK).unwrap(), ui.prefs);
        ui.prefs = ui.options(DISABLE).unwrap();
        assert!(!ui.prefs.enabled);
        assert!(!ui.options(TRUST).unwrap().enabled);
        route.kind = 0;
        assert!(digest(route).is_none());
    }
}
