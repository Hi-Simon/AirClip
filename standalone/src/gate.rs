// SPDX-License-Identifier: GPL-2.0-only
//! 每次切换网络、设置、暂停或退出都会作废旧工作。等待时不轮询 IPC 或剪贴板。
use crate::{lan::Lan, session::Signals};
use std::{
    net::Ipv4Addr,
    sync::{Arc, Condvar, Mutex, OnceLock},
    time::Duration,
};
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Network(Option<(Ipv4Addr, u8, Option<u32>)>);
impl Network {
    pub fn parse(addr: Option<&str>, prefix: Option<u64>) -> Self {
        match (addr.and_then(|v| v.parse::<Ipv4Addr>().ok()), prefix) {
            (Some(ip), Some(n @ 8..=30)) if ip.is_private() => Self(Some((ip, n as u8, None))),
            _ => Self(None),
        }
    }
    pub fn local(lan: Lan) -> Self {
        Self(Some((lan.ip, lan.prefix, Some(lan.index))))
    }
    pub fn lan(self) -> Option<Lan> {
        let (addr, bits, expected) = self.0?;
        let inventory = if_addrs::get_if_addrs().ok()?;
        let mut matches = inventory.iter().filter_map(|i| {
            if !i.is_oper_up() || i.is_loopback() {
                return None;
            }
            match &i.addr {
                if_addrs::IfAddr::V4(a) if a.ip == addr && a.prefixlen == bits => i.index,
                _ => None,
            }
        });
        let index = matches.next()?;
        if expected.is_some_and(|v| v != index) || matches.next().is_some() {
            return None;
        }
        Lan::from_inventory(index, &inventory)
            .ok()
            .filter(|n| n.ip == addr && n.prefix == bits)
    }
}
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Plan {
    pub configured: bool,
    pub enabled: bool,
    pub files: bool,
    pub paused: bool,
    /// 仅由独立版的显式确认触发，不持久化，退出或网络变化后不重放。
    pub unlink: bool,
    pub radio: bool,
    pub exit: bool,
    pub network: Network,
    pub generation: u64,
}
impl Plan {
    pub fn eligible(self) -> bool {
        self.configured && self.enabled && !self.exit && !self.unlink && !self.paused && !self.radio
    }
    pub fn change(&mut self, action: Command) -> bool {
        let old = *self;
        if self.exit {
            return false;
        }
        match action {
            Command::Config(on) => {
                self.unlink = false;
                self.files = false;
                self.configured = true;
                if self.enabled != on {
                    self.paused = false
                }
                self.enabled = on;
            }
            Command::EnableFiles => {
                self.configured = true;
                if !self.enabled {
                    self.paused = false;
                }
                self.enabled = true;
                self.files = true;
            }
            Command::Radio(b) => self.radio = b,
            Command::Net(n) => self.network = n,
            Command::Pause(v) if self.enabled => self.paused = v,
            Command::Retry if self.configured => self.generation = self.generation.wrapping_add(1),
            Command::Exit => self.exit = true,
            _ => (),
        }
        if old == *self {
            return false;
        }
        self.generation = old.generation.wrapping_add(1);
        true
    }
}
pub enum Command {
    Config(bool),
    EnableFiles,
    Radio(bool),
    Net(Network),
    Pause(bool),
    Retry,
    Exit,
}
struct Control {
    plan: Plan,
    active: Option<(u64, Arc<Signals>)>,
    enrollment: bool,
}
struct Bus {
    state: Mutex<Control>,
    wake: Condvar,
}
// 本地入口安装的授权版本检查也覆盖 Win32 回调、配对落盘和异步文件读取。
pub(crate) static ADMIT: OnceLock<fn() -> bool> = OnceLock::new();
static BUS: OnceLock<Bus> = OnceLock::new();
fn bus() -> &'static Bus {
    BUS.get().expect("入口已初始化")
}
pub fn init(net: Network) {
    let _ = BUS.set(Bus {
        state: Mutex::new(Control {
            plan: Plan {
                network: net,
                ..Default::default()
            },
            active: None,
            enrollment: false,
        }),
        wake: Condvar::new(),
    });
}
pub fn apply(action: Command) {
    commit(|p| p.change(action))
}
/// 在同一把锁中提交授权版本、网络与开关，避免取消后短暂按旧选项建立新会话。
pub(crate) fn commit(change: impl FnOnce(&mut Plan) -> bool) {
    configure(false, change)
}
pub(crate) fn configure(enroll: bool, change: impl FnOnce(&mut Plan) -> bool) {
    let mut s = bus().state.lock().unwrap();
    if !s.plan.exit && change(&mut s.plan) {
        s.enrollment = enroll && s.plan.eligible();
        if let Some((_, signals)) = s.active.take() {
            signals.request(4)
        }
        crate::ipc::cancel_waiter();
        drop(s);
        bus().wake.notify_all();
    }
}
pub fn quit() {
    apply(Command::Exit)
}
pub fn plan() -> Plan {
    bus().state.lock().unwrap().plan
}
pub fn begin(p: Plan) -> Option<Arc<Signals>> {
    let mut s = bus().state.lock().unwrap();
    if !p.eligible() || p != s.plan {
        return None;
    }
    let signal = Arc::new(Signals::default());
    s.active = Some((p.generation, signal.clone()));
    Some(signal)
}
// 独立版只在用户点击后允许进行一次新配对。锁屏、换网或重连都不能重新打开配对入口。
pub(crate) fn take_enrollment(p: Plan) -> bool {
    let mut s = bus().state.lock().unwrap();
    if p != s.plan || !p.eligible() || !s.active.as_ref().is_some_and(|(v, _)| *v == p.generation) {
        return false;
    }
    std::mem::take(&mut s.enrollment)
}
pub fn cancel_active() {
    if let Some((_, sig)) = bus().state.lock().unwrap().active.take() {
        sig.request(4);
        crate::ipc::cancel_waiter();
    }
}
pub fn current() -> bool {
    let s = bus().state.lock().unwrap();
    s.plan.eligible()
        && ADMIT.get().is_none_or(|admit| admit())
        && s.active
            .as_ref()
            .is_some_and(|(g, _)| *g == s.plan.generation)
}
pub fn paste_event() {
    let s = bus().state.lock().unwrap();
    if let Some((_, sig)) = &s.active {
        sig.request(1)
    }
}
pub fn copy_event() {
    let s = bus().state.lock().unwrap();
    if let Some((_, sig)) = &s.active {
        sig.request(2)
    }
}
pub fn wait(p: Plan, delay: Option<Duration>) {
    let b = bus();
    let s = b.state.lock().unwrap();
    let same = |state: &mut Control| state.plan == p && !state.plan.exit;
    match delay {
        Some(d) => drop(b.wake.wait_timeout_while(s, d, same).unwrap()),
        None => drop(b.wake.wait_while(s, same).unwrap()),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_explicit_on() {
        let mut p = Plan::default();
        assert!(!p.eligible());
        assert!(!p.change(Command::Pause(false)));
        p.change(Command::Config(true));
        assert!(p.eligible());
        p.change(Command::Radio(true));
        assert!(!p.eligible());
        p.change(Command::Pause(true));
        p.change(Command::Radio(false));
        assert!(!p.eligible());
        p.change(Command::Config(false));
        p.change(Command::Retry);
        assert!(!p.eligible());
        p.change(Command::Exit);
        p.change(Command::Config(true));
        assert!(!p.eligible());
    }
    #[test]
    fn cannot_fall_back_to_arbitrary_addresses() {
        for bad in [
            "",
            "::1",
            "127.0.0.1",
            "0.0.0.0",
            "169.254.8.2",
            "8.8.8.8",
            "not-an-address",
        ] {
            assert_eq!(Network::parse(Some(bad), Some(24)), Network(None))
        }
        assert_ne!(
            Network::parse(Some("192.168.2.17"), Some(24)),
            Network(None)
        );
        assert_eq!(
            Network::parse(Some("192.168.2.17"), Some(33)),
            Network(None)
        )
    }
    #[test]
    fn duplicate_events_do_not_restart() {
        let mut p = Plan::default();
        p.change(Command::Config(true));
        assert!(!p.change(Command::Config(true)));
        assert!(p.change(Command::Net(Network::parse(Some("10.0.0.2"), Some(16)))));
        assert_eq!(p.generation, 2)
    }
}
