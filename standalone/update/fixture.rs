// SPDX-License-Identifier: GPL-2.0-only
//! 经 check.ps1 单独编译。只向升级模块提供测试目录、虚构 HTTP 响应和退出码。
//! 不包含同步引擎、Windows 剪贴板、配对、用户已知目录或网络实现。
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

static READY: AtomicBool = AtomicBool::new(false);
#[unsafe(no_mangle)]
extern "C" fn nc_update_wake() {
    READY.store(true, Ordering::Release);
}

fn lab() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let base = exe
        .ancestors()
        .find(|d| d.join("fixture.guard").is_file())
        .unwrap();
    assert_eq!(
        fs::read(base.join("fixture.guard")).unwrap(),
        b"AirClip-Update-Fixture"
    );
    base.to_owned()
}

mod images {
    pub mod https {
        use std::io::{Cursor, Read};
        pub struct Reader(u32, std::cell::RefCell<Cursor<Vec<u8>>>);
        impl Reader {
            pub fn get(host: &str, path: &str) -> Result<Self, ()> {
                let dir = crate::lab();
                std::fs::write(dir.join("checked"), b"checked").unwrap();
                match (host, path) {
                    ("github.com", "/Hi-Simon/AirClip/releases/latest") => {
                        Ok(Self(302, Default::default()))
                    }
                    (
                        "github.com",
                        "/Hi-Simon/AirClip/releases/download/v8.1.2/AirClip-8.1.2-Desktop-x64.nku",
                    ) => Ok(Self(
                        200,
                        Cursor::new(std::fs::read(dir.join("fixture.nku")).map_err(|_| ())?).into(),
                    )),
                    _ => Err(()),
                }
            }
            pub fn location(&self) -> Result<String, ()> {
                Ok("https://github.com/Hi-Simon/AirClip/releases/tag/v8.1.2".to_owned())
            }
            pub fn status(&self) -> Result<Option<u32>, ()> {
                Ok(Some(self.0))
            }
            pub fn length(&self) -> Result<Option<u32>, ()> {
                Ok(Some(self.1.borrow().get_ref().len() as u32))
            }
            pub fn read(&self, b: &mut [u8]) -> Result<usize, ()> {
                self.1.borrow_mut().read(b).map_err(|_| ())
            }
        }
    }
}

mod desktop {
    pub fn retained_image(cipher: &[u8]) -> bool {
        cipher == b"fixture-confirmed-only"
    }
    const DESKTOP_MUTEX: windows_sys::core::PCWSTR =
        windows_sys::w!("Local\\AirClip.UpdateFixture.1");
    pub fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }
    pub fn fail(_: &str) {
        std::fs::write(crate::lab().join("error"), b"error").unwrap()
    }
    pub mod settings {
        pub fn location() -> Result<std::path::PathBuf, ()> {
            Ok(crate::lab().join("user-data"))
        }
        pub fn validate(p: &std::path::Path, _: bool) -> Result<(), ()> {
            if p == location()? { Ok(()) } else { Err(()) }
        }
    }
    pub mod update;
    pub fn invoke(id: u32) -> u32 {
        update::control(id, std::ptr::null_mut(), 0)
    }
    pub fn apply(tray: bool) {
        update::apply(tray)
    }
    pub fn probe() -> i32 {
        update::probe_code()
    }
    pub fn stop() {
        update::stop(true)
    }
}

fn main() {
    use desktop::invoke;
    let root = lab();
    let arg = std::env::args().nth(1).unwrap();
    let file = |name: &str, s: &str| fs::write(root.join(name), s).unwrap();
    match arg.as_str() {
        "--update-probe" => {
            file("probe", env!("CARGO_PKG_VERSION"));
            std::process::exit(if root.join("bad-probe").exists() {
                1
            } else {
                desktop::probe()
            });
        }
        "--apply-update" | "--apply-update-tray" => desktop::apply(arg.ends_with("-tray")),
        "--after-update" | "--after-update-tray" => {
            let flags = invoke(if arg.ends_with("-tray") { 13 } else { 12 });
            file(
                "restarted",
                &format!("{} {arg} {flags}", env!("CARGO_PKG_VERSION")),
            );
        }
        "--fixtures-auto" | "--fixtures-manual" | "--fixtures-off" | "--fixtures-noop" => {
            let initial = invoke(10);
            assert_eq!(initial & 16, 0);
            let action = if arg.ends_with("-manual") { 2 } else { 1 };
            if arg.ends_with("-off") {
                assert_eq!(invoke(3) & 1, 0)
            }
            let mut bits = invoke(action);
            for _ in 0..400 {
                if bits & 2 == 0 {
                    break;
                }
                thread::sleep(Duration::from_millis(25));
                bits = invoke(0);
            }
            assert_eq!(bits & 2, 0);
            if bits & 4 != 0 && arg.ends_with("-manual") {
                desktop::stop()
            }
            file("state", &bits.to_string());
        }
        "--fixtures-launch" | "--fixtures-tray" => {
            let bits = invoke(if arg.ends_with("-tray") { 11 } else { 10 });
            file("state", &bits.to_string());
        }
        _ => panic!("测试参数无效"),
    }
}
