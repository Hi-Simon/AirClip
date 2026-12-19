// SPDX-License-Identifier: GPL-2.0-only
//! NekoClip 两个入口唯一的业务库。只有入口能确定运行环境，插件清单和 IPC 均不能切换模式。
use std::{path::PathBuf, sync::OnceLock};
type Check<T> = std::result::Result<T, &'static str>;
static DATA: OnceLock<PathBuf> = OnceLock::new();
const PAIR_STORE: (&[u8], &str) = (b"NekoClip/Standalone/1", "wireless-pair.v1");
const ID: &str = "local.simon.nekoclip";
mod body;
mod compat;
mod images;
mod markup;
mod mixed;
mod outgoing;
mod resource;
mod rich;
mod webarchive;
mod wire;
const LIMIT: usize = resource::DATA;

// 共享的诊断模块用 println 报告进度，插件不向 NPP 管道转发设备或调试输出。
macro_rules! println { ($($x:tt)*) => {{ let _ = format_args!($($x)*); }}; }
#[path = "../../transport/src/control.rs"]
#[allow(dead_code)]
mod abi;
use abi::{Fault, Result};
#[path = "../../tests/Device/ddi/src/apple.rs"]
mod apple;
#[path = "../../transport/wireless/src/binding.rs"]
mod binding;
#[path = "../../transport/src/board.rs"]
mod board;
#[path = "../../tests/Device/ddi/src/bundle.rs"]
mod bundle;
mod demand;
#[path = "../../tests/Device/ddi/src/device.rs"]
#[allow(dead_code)]
mod device;
#[path = "../../tests/Device/wifi/src/discover.rs"]
mod discover;
mod document;
#[path = "../../transport/wireless/src/endpoint.rs"]
mod endpoint;
mod engine;
mod file_link;
#[path = "../../tests/Device/wifi/src/lan.rs"]
mod lan;
mod lease;
#[path = "../../tests/Device/wifi/src/link.rs"]
#[allow(dead_code)]
mod link;
mod media;
#[path = "../../transport/wireless/src/receipt.rs"]
mod receipt;
#[path = "../../transport/wireless/src/recovery.rs"]
#[allow(dead_code)]
mod recovery;
#[cfg(test)]
#[allow(dead_code)]
mod resolve;
mod session;
#[path = "../../tests/Device/ddi/src/transport.rs"]
#[allow(dead_code)]
mod transport;

mod bridge;
mod desktop;
pub use desktop::desktop_main;
mod enroll;
mod gate;
mod ipc;
mod pin;
mod pixels;
mod run;
#[cfg(test)]
mod station;
mod vault;
#[cfg_attr(test, allow(dead_code))]
mod win;
#[cfg(test)]
mod wire_tests;
use enroll::NAME;

#[link(name = "advapi32")]
unsafe extern "system" {
    fn GetTokenInformation(
        token: isize,
        class: u32,
        data: *mut u32,
        len: u32,
        needed: *mut u32,
    ) -> i32;
}
fn interactive() -> Check<()> {
    use windows_sys::Win32::System::StationsAndDesktops::*;
    let mut name = [0u16; 32];
    let mut n = 0;
    let ok = unsafe {
        let d = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
        if d.is_null() {
            return Err("当前桌面不可用");
        }
        let r = GetUserObjectInformationW(d, UOI_NAME, name.as_mut_ptr().cast(), 64, &mut n);
        CloseDesktop(d);
        r != 0 && name.starts_with(&[68, 101, 102, 97, 117, 108, 116, 0])
    };
    if ok {
        Ok(())
    } else {
        Err("当前桌面已锁定，验证取消")
    }
}

fn args() -> Check<gate::Network> {
    let mut ac = 0;
    let mut needed = 0;
    // TokenIsAppContainer。即使在包目录内双击 EXE 也不会建立会话。
    if unsafe { GetTokenInformation(-4, 29, &mut ac, 4, &mut needed) } == 0 || ac != 1 {
        return Err("需要原版插件沙箱");
    }
    let bin = std::env::current_exe().map_err(|_| "插件位置不可用")?;
    let folder = bin
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|p| p.to_str())
        .ok_or("无插件目录")?;
    if folder != ID {
        return Err("插件编号不匹配");
    }
    let mut args = std::env::args_os().skip(1);
    let mut addr = None;
    let mut prefix = None;
    let mut data = None;
    while let Some(k) = args.next() {
        let v = args.next().ok_or("参数不完整")?;
        match k.to_str() {
            Some("--data") if data.is_none() => data = Some(PathBuf::from(v)),
            Some("--address") if addr.is_none() => addr = Some(v),
            Some("--prefix") if prefix.is_none() => prefix = Some(v),
            Some("--name" | "--folder") => {}
            _ => return Err("未识别启动参数"),
        }
    }
    let root = data.ok_or("缺少宿主数据目录")?;
    if !root.is_absolute()
        || root.file_name().and_then(|v| v.to_str()) != Some(ID)
        || !root
            .symlink_metadata()
            .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
    {
        return Err("数据目录与插件不匹配");
    }
    DATA.set(root).map_err(|_| "重复初始化")?;
    Ok(gate::Network::parse(
        addr.as_ref().and_then(|a| a.to_str()),
        prefix
            .as_ref()
            .and_then(|p| p.to_str())
            .and_then(|p| p.parse().ok()),
    ))
}
pub fn plugin_main() {
    std::panic::set_hook(Box::new(|_| {}));
    let Ok(net) = args() else {
        std::process::exit(2)
    };
    gate::init(net);
    // 标准输入和设备工作互不阻塞。没有配置或开关关闭时，不开启剪贴板监听。
    if std::thread::Builder::new()
        .name("npp".into())
        .spawn(|| {
            let _ = std::panic::catch_unwind(ipc::input);
            gate::quit();
        })
        .is_err()
    {
        return;
    }
    run::serve();
}
