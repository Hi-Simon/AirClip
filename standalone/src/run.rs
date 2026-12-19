// SPDX-License-Identifier: GPL-2.0-only
//! 长期运行只有一份设备身份。只有完成设备核验且插件明确启用，才允许申请签名和收发。
use crate::{
    Fault, LIMIT, Result, abi, apple,
    binding::Scope,
    bridge, bundle,
    device::{self, State},
    engine, enroll,
    gate::{self, Plan},
    interactive, ipc,
    lan::Lan,
    pin,
    receipt::{Exclusive, Receipt},
    recovery,
    session::{Config, Signals},
    vault, win,
};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use tokio::time::{sleep, timeout};

const RETRY: Duration = Duration::from_secs(4);
const MAX_RETRY: Duration = Duration::from_secs(60);
fn check() -> Result<()> {
    if !ipc::authorized() {
        Err(Fault::Denied)
    } else if interactive().is_err() {
        Err(Fault::Locked)
    } else {
        Ok(())
    }
}
fn assets() -> Result<PathBuf> {
    let exe = std::env::current_exe().map_err(|_| Fault::NeedsAssets)?;
    let dir = exe.parent().ok_or(Fault::NeedsAssets)?.join("ddi");
    if !dir
        .symlink_metadata()
        .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
    {
        return Err(Fault::NeedsAssets);
    }
    Ok(dir)
}
pub(crate) fn config() -> Config {
    Config {
        send: true,
        receive: true,
        limit: LIMIT,
        factor: 1,
    }
}

async fn start_image(
    scope: Scope,
) -> Result<(
    crate::endpoint::Connected,
    idevice::cryptexd::CryptexInstallRequest,
)> {
    let dir = assets()?;
    check()?;
    let mut conn = device::open(scope).await?;
    check()?;
    if conn.state().await.map_err(|_| Fault::ImageFailed)? != State::Absent
        || conn.mounted().await.map_err(|_| Fault::ImageFailed)?
        || conn.board_visible()
    {
        return Err(Fault::ExistingImage);
    }
    ipc::status("正在核对开发者映像并向 Apple 申请签名", "neutral", "pause");
    let images = bundle::assets(&dir).map_err(|_| Fault::NeedsAssets)?;
    bundle::root(&dir).map_err(|_| Fault::NeedsAssets)?;
    apple::check_fields(&images).map_err(|_| Fault::NeedsAssets)?;
    let valid = || {
        check().map_err(|_| "已停止签名")?;
        scope
            .record()
            .map(|_| ())
            .map_err(|_| "配对或当前网络已改变")
    };
    let req = conn
        .prepare_guarded(&dir, images, valid, valid)
        .await
        .map_err(|_| Fault::ImageFailed)?;
    conn.preconditions()
        .await
        .map_err(|_| Fault::ExistingImage)?;
    scope.current()?;
    check()?;
    Ok((conn, req))
}

async fn interrupted(signals: &Signals) {
    tokio::select! {
        _=signals.cancelled()=>(),
        _=async{
            let mut tick=std::time::SystemTime::now();
            loop{
                sleep(Duration::from_millis(950)).await;
                // 休眠可能跨过整个轮询周期。唤醒后重新建立两端基线，不发送离线期间的内容。
                if !tick.elapsed().is_ok_and(|d|d < Duration::from_secs(8)) || check().is_err(){
                    gate::cancel_active();
                    break
                }
                tick=std::time::SystemTime::now();
            }
        }=>()
    }
}
async fn enroll_one(lan: Lan, signals: &Signals) -> Result<()> {
    check()?;
    pin::Dialog::check().map_err(|_| Fault::Internal)?;
    tokio::select! {
        biased;
        _=interrupted(signals)=>Err(Fault::Denied),
        r=Box::pin(enroll::pair(lan))=>r.map_err(|_|Fault::Trust)
    }
}
async fn stream(scope: Scope, record: Receipt, signals: &Signals) -> Result<()> {
    let phone = device::open(scope).await?;
    record.validate()?;
    check()?;
    if !record.owned_by(Some(record), scope.digest) {
        return Err(Fault::RecoveryPending);
    }
    struct Files;
    impl Drop for Files {
        fn drop(&mut self) {
            if let Some(h) = ipc::local() {
                (h.stop_files)()
            }
        }
    }
    let _files = Files;
    let _codecs = crate::pixels::CodecSession::begin();
    let win = win::Listener::start().ok_or(Fault::ClipboardOpen)?;
    bridge::attach(win.handle());
    let result = Box::pin(engine::run(phone, config(), bridge::host, signals)).await;
    drop(win);
    result
}
async fn ensure_image(
    lan: Lan,
    signals: &Signals,
    live: &mut Option<Receipt>,
) -> Result<(Scope, Receipt)> {
    check()?;
    let scope = Scope::local(lan.index, None)?;
    if scope.lan != lan {
        return Err(Fault::WirelessBinding);
    }
    if live.is_none() {
        ipc::status("正在连接已配对的 iPhone", "neutral", "pause");
        Receipt::vacant()?;
        let (mut phone, req) = tokio::select! {
            biased;
            _=interrupted(signals)=>return Err(Fault::Denied),
            r=timeout(Duration::from_secs(85),Box::pin(start_image(scope)))=>r.map_err(|_|Fault::Expired)??,
        };
        check()?;
        scope.record()?;
        // 提交前同步落盘。出现中断时，同一个插件下次启动可用独立新连接复核。
        let record = Receipt::reserve(scope)?;
        ipc::status(
            "正在临时加载开发者映像，请保持 iPhone 解锁",
            "neutral",
            "pause",
        );
        // 完成落盘后才能加载。若授权变化，中止传输并交给下一轮按原范围复核。
        check()?;
        let loaded = tokio::select! {
            biased;
            _=interrupted(signals)=>false,
            result=timeout(Duration::from_secs(150),Box::pin(phone.load(req)))=>matches!(result,Ok(Ok(()))),
        };
        if !loaded {
            return Err(Fault::ImageFailed);
        }
        // 预留凭据只能触发恢复检查。确认加载成功后才允许复用当前会话。
        *live = Some(record);
        phone.close().await;
        sleep(Duration::from_millis(600)).await;
    }
    let record = live.ok_or(Fault::RecoveryPending)?;
    if record.binding != scope.digest {
        return Err(Fault::RecoveryPending);
    }
    check()?;
    Ok((scope, record))
}
async fn cycle(lan: Lan, signals: &Signals, live: &mut Option<Receipt>) -> Result<()> {
    let (scope, record) = ensure_image(lan, signals, live).await?;
    ipc::status("正在核对设备和剪贴板服务", "neutral", "pause");
    tokio::select! {
        biased;
        _=interrupted(signals)=>Err(Fault::Denied),
        r=Box::pin(stream(scope,record,signals))=>r
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Work {
    Quit,
    Idle,
    WaitRadio,
    Clean,
    Connect,
}
fn next(p: Plan, pending: bool, live: bool) -> Work {
    if p.exit {
        return Work::Quit;
    }
    if !p.configured {
        return Work::Idle;
    }
    if p.radio && (p.enabled || pending) {
        return Work::WaitRadio;
    }
    if pending && (!live || !p.enabled || p.paused) {
        return Work::Clean;
    }
    if !p.enabled || p.paused {
        return Work::Idle;
    }
    Work::Connect
}
fn issue(code: Fault) -> &'static str {
    match code {
        Fault::Incompatible => "请核对 iOS 27.2.1 和开发者模式",
        Fault::ExistingImage => "检测到已有的开发者映像，未改动。请先结束其他调试会话",
        Fault::NeedsAssets => "映像材料缺失或校验失败，请用本机完整包重装",
        Fault::InUse => "已有会话，请先停止其他 NekoClip 实例",
        Fault::WirelessBinding if ipc::local().is_some() => "当前网络不可用，等待网络恢复",
        Fault::WirelessBinding => "当前网络不可用，等待 NekoDrop 更新网络",
        Fault::Trust | Fault::WrongPhone => "无法核对手机身份。请检查配对，记录未被覆盖",
        Fault::Locked | Fault::LockUnknown => "等待两端解锁",
        Fault::Offline | Fault::Disconnected | Fault::Expired => "等待同一局域网内的已配对 iPhone",
        Fault::RecoveryPending => "待复核映像，请在原网络解锁手机。无法恢复时请重启手机后重试",
        Fault::ClipboardMissing | Fault::ClipboardOpen => "剪贴板服务未就绪，请检查两端状态",
        Fault::ImageFailed => "临时映像准备失败，请检查开发者模式与 Apple 连接",
        Fault::Denied => "授权或桌面状态发生变化，已暂停",
        _ => "连接未完成，请稍后再试",
    }
}
fn cleanup(lan: Lan, live: Option<Receipt>) -> Result<()> {
    let record = Receipt::read()?;
    // 绝不越过宿主指定的接口去另一个网络处理旧回执。
    if ipc::local().is_some_and(|h| !(h.permitted)())
        || record.interface != lan.index
        || !gate::plan().network.lan().is_some_and(|l| l == lan)
    {
        return Err(Fault::RecoveryPending);
    }
    ipc::status("已停止同步，正在卸载并复核临时映像", "neutral", "");
    let plan = gate::plan();
    recovery::finish_when(live, || {
        gate::plan() == plan
            && !plan.radio
            && interactive().is_ok()
            && ipc::local().is_none_or(|h| (h.permitted)())
    })
}
fn next_delay(previous: Duration, stable: bool) -> Duration {
    if stable {
        RETRY
    } else {
        (previous * 2).min(MAX_RETRY)
    }
}
/// 返回 true 表示桌面入口已停用且没有待复核回执，可以释放工作线程。
pub fn serve() -> bool {
    let mut live = None;
    let mut epoch = 0;
    let mut wait = RETRY;
    let mut paused_after_error = None;
    let mut grant = false;
    let mut misses = 0;
    let mut guard = None;
    loop {
        let p = gate::plan();
        if p.exit {
            // 桌面入口仍有主窗口和网络监控，退出时尽力完成最后一次恢复。
            // NPP 退出必须遵循宿主的终止期限，未完成时始终保留回执。
            if let Some(h) = ipc::local()
                && guard.is_some()
                && (h.permitted)()
                && interactive().is_ok()
                && Receipt::vacant().is_err()
                && let Some(lan) = p.network.lan()
            {
                let _ = cleanup(lan, live);
            }
            break;
        }
        if epoch != p.generation {
            epoch = p.generation;
            wait = RETRY;
            grant = false;
            misses = 0;
            paused_after_error = None;
        }
        let pending = live.is_some() || Receipt::vacant().is_err();
        let step = next(p, pending, live.is_some());
        match step {
            Work::Quit => break,
            Work::Idle => {
                if p.configured {
                    if p.paused {
                        ipc::status("已暂停，本次可点击继续", "neutral", "resume")
                    } else {
                        ipc::status("", "neutral", "")
                    }
                }
                drop(guard.take());
                if ipc::local().is_some() && !p.enabled {
                    return true;
                }
                gate::wait(p, None);
                continue;
            }
            Work::WaitRadio => {
                ipc::status("AirDrop 正忙，剪贴板已暂停", "neutral", "");
                gate::wait(p, None);
                continue;
            }
            _ => (),
        }
        if let Some(reason) = paused_after_error
            && !pending
        {
            ipc::status(reason, "warn", "retry");
            drop(guard.take());
            gate::wait(p, None);
            continue;
        }
        if interactive().is_err() {
            ipc::status("等待 Windows 解锁", "neutral", "");
            gate::wait(p, Some(Duration::from_secs(2)));
            continue;
        }
        let Some(lan) = p.network.lan() else {
            if pending {
                ipc::status("正在等待原局域网以核实临时映像", "warn", "retry")
            } else {
                ipc::status(
                    if ipc::local().is_some() {
                        "等待已确认的本地网络"
                    } else {
                        "等待 NekoDrop 连接本地网络"
                    },
                    "neutral",
                    "retry",
                )
            }
            // 两个入口都支持网络变更事件。没有候选地址时不重读磁盘、不轮询网卡。
            if !pending {
                drop(guard.take())
            }
            gate::wait(
                p,
                (p.network != Default::default()).then_some(Duration::from_secs(8)),
            );
            continue;
        };
        if guard.is_none() {
            guard = Exclusive::take()
                .ok()
                .and_then(|e| crate::lease::acquire().map(|lease| (e, lease)));
            if guard.is_none() {
                ipc::status(issue(Fault::InUse), "warn", "retry");
                gate::wait(p, Some(RETRY));
                continue;
            }
        }
        if step == Work::Clean {
            if cleanup(lan, live).is_err() {
                ipc::status(issue(Fault::RecoveryPending), "warn", "retry");
                gate::wait(p, Some(wait));
                wait = next_delay(wait, false);
                continue;
            }
            live = None;
            if !p.enabled || p.paused {
                ipc::status(
                    "已确认临时映像已卸载，配对已保留",
                    "ok",
                    if p.paused { "resume" } else { "" },
                );
                drop(guard.take());
                gate::wait(p, Some(Duration::from_secs(5)));
            }
            continue;
        }
        let Some(signals) = gate::begin(p) else {
            continue;
        };
        if !grant && !ipc::write_allowed() {
            gate::cancel_active();
            paused_after_error = Some(if ipc::local().is_some() {
                "请确认当前网络及桌面授权后重试"
            } else {
                "请开启写入剪贴板权限，并确认原版宿主可响应"
            });
            // 权限变化期间已有的会话不得继续。
            live = None;
            continue;
        }
        grant = true;
        bridge::attach(0);
        let Ok(rt) = abi::runtime() else { break };
        if vault::path().ok().and_then(|f| f.try_exists().ok()) == Some(false) {
            if pending {
                gate::cancel_active();
                live = None;
                paused_after_error = Some(issue(Fault::Trust));
                continue;
            }
            let outcome = rt.block_on(Box::pin(enroll_one(lan, &signals)));
            if outcome.is_err() {
                gate::cancel_active();
                paused_after_error = Some("配对未完成或已取消。请解锁手机后重试");
                continue;
            }
        }
        let start = Instant::now();
        let result = rt.block_on(Box::pin(cycle(lan, &signals, &mut live)));
        gate::cancel_active();
        drop(rt);
        if gate::plan() != p {
            continue;
        }
        if let Some(reason) = bridge::fault() {
            paused_after_error = Some(reason);
            live = None;
            continue;
        }
        let err = result.err().unwrap_or(Fault::Disconnected);
        if matches!(err, Fault::ClipboardMissing | Fault::ClipboardOpen) {
            misses += 1
        } else {
            misses = 0
        }
        let fatal = matches!(
            err,
            Fault::ExistingImage
                | Fault::NeedsAssets
                | Fault::Trust
                | Fault::WrongPhone
                | Fault::Incompatible
                | Fault::ImageFailed
                | Fault::Internal
        );
        if fatal || err == Fault::RecoveryPending || misses > 3 {
            live = None;
            if fatal || misses > 3 {
                paused_after_error = Some(issue(err))
            }
            continue;
        }
        ipc::status(issue(err), "neutral", "retry");
        let stable = start.elapsed() > Duration::from_secs(40);
        gate::wait(
            p,
            Some(if stable || misses > 0 {
                Duration::from_secs(1)
            } else {
                wait
            }),
        );
        wait = next_delay(wait, stable);
    }
    false
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::Command;
    #[test]
    fn default_off_unbind_and_crash_recovery() {
        let mut p = Plan::default();
        assert_eq!(next(p, true, false), Work::Idle);
        p.change(Command::Config(false));
        assert_eq!(next(p, false, false), Work::Idle);
        assert_eq!(next(p, true, false), Work::Clean);
        p.change(Command::Config(true));
        assert_eq!(next(p, true, false), Work::Clean);
        assert_eq!(next(p, false, false), Work::Connect);
        assert_eq!(next(p, true, true), Work::Connect);
        p.change(Command::Radio(true));
        assert_eq!(next(p, true, true), Work::WaitRadio);
        p.change(Command::Radio(false));
        p.change(Command::Pause(true));
        assert_eq!(next(p, true, true), Work::Clean);
        p.change(Command::Exit);
        assert_eq!(next(p, true, true), Work::Quit);
    }
    #[test]
    fn no_unbounded_backoff() {
        let mut d = RETRY;
        for _ in 0..150 {
            d = next_delay(d, false);
            assert!(d <= MAX_RETRY)
        }
        assert_eq!(d, MAX_RETRY);
        assert_eq!(next_delay(d, true), RETRY);
        assert_eq!(config().limit, crate::resource::DATA);
        assert!(config().send && config().receive && config().factor == 1);
    }
}
