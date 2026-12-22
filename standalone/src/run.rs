// SPDX-License-Identifier: GPL-2.0-only
//! 长期运行只有一份设备身份。只有完成设备核验且插件明确启用，才允许申请签名和收发。
use crate::{
    Fault, LIMIT, Result, abi, apple,
    binding::Scope,
    bridge, bundle, device, engine, enroll,
    gate::{self, Plan},
    interactive, ipc,
    lan::Lan,
    pin,
    receipt::{Exclusive, Receipt},
    recovery,
    session::{Config, Signals},
    vault, win,
};
use std::time::Duration;
use tokio::time::{sleep, timeout};

#[path = "retention.rs"]
pub(crate) mod retention;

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
pub(crate) fn config() -> Config {
    Config {
        send: true,
        receive: true,
        limit: LIMIT,
        factor: 1,
    }
}

enum Install {
    Existing,
    Cryptex(idevice::cryptexd::CryptexInstallRequest),
    Personalized(device::personalized::Prepared),
}
fn image_error(e: &'static str) -> Fault {
    match e {
        device::OCCUPIED => Fault::ExistingImage,
        device::personalized::DIFFERENT => Fault::HardwareMismatch,
        "Apple 未返回成功的个性化签名" => Fault::TicketRejected,
        _ => Fault::ImageFailed,
    }
}
async fn start_image(scope: Scope) -> Result<(crate::endpoint::Connected, Install)> {
    use crate::{
        bundle::catalog::ImageKind,
        compat::{Phone, Route},
        images::{self, Portion},
    };
    check()?;
    let mut conn = device::open(scope).await?;
    let phone = Phone::identify(&mut conn).await?;
    check()?;
    let valid = || {
        check().map_err(|_| "已停止签名")?;
        scope
            .record()
            .map(|_| ())
            .map_err(|_| "配对或当前网络已改变")
    };
    ipc::identified(phone.release.to_string());
    let selected = match phone.route(&conn)? {
        Route::Existing => {
            // 不接管其他程序或系统已发布的服务。后续仍核对剪贴板服务声明、身份、权限和锁屏状态。
            ipc::status(
                &format!("iOS {} · 检查已有剪贴板服务", phone.release),
                "neutral",
                "pause",
            );
            return Ok((conn, Install::Existing));
        }
        Route::Image(kind) => kind,
    };
    let mut identity = None;
    let mut kind = selected;
    if selected == ImageKind::Personalized {
        conn.personal_empty().await.map_err(image_error)?;
        ipc::status(
            &format!("iOS {} · 正在匹配机型和映像清单", phone.release),
            "neutral",
            "pause",
        );
        let dir = images::prepare(scope, phone.release, kind, Portion::Manifest).await?;
        check()?;
        scope.record()?;
        match conn.match_personal(&dir, &phone.product).await {
            Ok(row) => identity = Some(row),
            // 只有清单确实没有该硬件且系统和服务都支持通用映像时才换路径。
            // 网络、信任、文件完整性或 Apple 签名检查失败一律不会引发切换。
            Err(device::personalized::DIFFERENT) if phone.can_use_generic(&conn) => {
                kind = ImageKind::Cryptex
            }
            Err(err) => return Err(image_error(err)),
        }
    }
    if kind == ImageKind::Cryptex {
        conn.preconditions().await.map_err(image_error)?;
    }
    ipc::status(
        &format!("iOS {} · 核验 {} 映像", phone.release, kind.name()),
        "neutral",
        "pause",
    );
    let dir = images::prepare(scope, phone.release, kind, Portion::All).await?;
    check()?;
    scope.record()?;
    if !crate::endpoint::unlocked(&mut conn.lock).await? {
        return Err(Fault::Locked);
    }
    if !device::developer_enabled(&mut conn.lock)
        .await
        .map_err(|_| Fault::Disconnected)?
    {
        return Err(Fault::Incompatible);
    }
    if Phone::identify(&mut conn).await? != phone {
        return Err(Fault::WrongPhone);
    }
    ipc::status(
        &format!(
            "iOS {} · 正在核对 {} 个性化签名",
            phone.release,
            kind.name()
        ),
        "neutral",
        "pause",
    );
    let req = match (kind, identity) {
        (ImageKind::Cryptex, None) => {
            let images = bundle::assets(&dir).map_err(|_| Fault::AssetMismatch)?;
            bundle::root(&dir).map_err(|_| Fault::AssetMismatch)?;
            apple::check_fields(&images).map_err(|_| Fault::AssetMismatch)?;
            let request = conn
                .prepare_guarded(&dir, images, valid, valid)
                .await
                .map_err(image_error)?;
            conn.preconditions().await.map_err(image_error)?;
            Install::Cryptex(request)
        }
        (ImageKind::Personalized, Some(row)) => Install::Personalized(
            conn.prepare_personal(&dir, row, valid)
                .await
                .map_err(image_error)?,
        ),
        _ => return Err(Fault::Internal),
    };
    scope.current()?;
    check()?;
    Ok((conn, req))
}
fn image_status(step: crate::transport::UploadStage) {
    use crate::transport::UploadStage;
    let desktop = ipc::local().is_some();
    let (text, tone) = match step {
        UploadStage::Writing(bytes) => (
            format!(
                "临时映像已写入通道 {:.1} MiB，请保持 iPhone 解锁。连接后再复制。",
                bytes as f64 / 1048576.0
            ),
            "upload",
        ),
        UploadStage::Confirming => (
            "映像已发出，正在等待 iPhone 确认。连接后再复制。".to_owned(),
            "verifying",
        ),
    };
    ipc::status(&text, if desktop { tone } else { "neutral" }, "pause");
}

// 保留独立总时限以覆盖建连和异常的低速响应。进度看门狗会更早终止停滞的上传。
async fn bounded_install(task: impl Future<Output = crate::Check<()>>) -> bool {
    matches!(timeout(Duration::from_secs(420), task).await, Ok(Ok(())))
}

async fn send_image(
    phone: &mut crate::endpoint::Connected,
    request: Install,
    receipt: Receipt,
) -> crate::Check<()> {
    let scope = phone.link.scope;
    let allowed = || {
        check().map_err(|_| "已停止加载")?;
        receipt.validate().map_err(|_| "恢复回执发生变化")?;
        scope.record().map_err(|_| "原连接已变更")?;
        Ok(())
    };
    allowed()?;
    match request {
        Install::Cryptex(req) => phone.load_observed(req, image_status).await,
        Install::Personalized(req) => phone.load_personal(req, allowed, image_status).await,
        Install::Existing => Err("现有服务无需加载"),
    }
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
// 只有本模块能把已核实的同一条连接交给剪贴板引擎。
pub(crate) struct Ready(crate::endpoint::Connected);
impl Ready {
    pub(crate) fn into_phone(self) -> crate::endpoint::Connected {
        self.0
    }
}

async fn stream(
    scope: Scope,
    record: Option<Receipt>,
    existing: Option<crate::endpoint::Connected>,
    signals: &Signals,
) -> Result<()> {
    check()?;
    let already_checked = existing.is_some();
    let mut phone = match existing {
        Some(phone) if phone.link.scope.digest == scope.digest => phone,
        Some(_) => return Err(Fault::WrongPhone),
        None => device::open(scope).await?,
    };
    check()?;
    if let Some(owner) = record {
        owner.validate()?;
        if !owner.reusable(scope, ipc::local().is_some()) {
            return Err(Fault::RecoveryPending);
        }
        if !already_checked {
            timeout(
                Duration::from_secs(18),
                retention::verify_fresh(&mut phone, owner),
            )
            .await
            .map_err(|_| Fault::Expired)??;
        }
    } else {
        Receipt::vacant()?;
        if !phone.board_visible() {
            return Err(Fault::ClipboardMissing);
        }
    }
    struct Files;
    impl Drop for Files {
        fn drop(&mut self) {
            if let Some(h) = ipc::local() {
                (h.stop_files)()
            }
        }
    }
    check()?;
    let _files = Files;
    let _codecs = crate::pixels::CodecSession::begin();
    let win = win::Listener::start().ok_or(Fault::ClipboardOpen)?;
    bridge::attach(win.handle());
    let result = Box::pin(engine::run(
        Ready(phone),
        config(),
        bridge::host,
        signals,
        record,
    ))
    .await;
    drop(win);
    result
}

async fn ensure_image(
    lan: Lan,
    signals: &Signals,
    live: &mut Option<Receipt>,
) -> Result<(Scope, Option<Receipt>, Option<crate::endpoint::Connected>)> {
    check()?;
    let scope = Scope::local(lan.index, None)?;
    if scope.lan != lan {
        return Err(Fault::WirelessBinding);
    }
    if ipc::local().is_some() && (live.is_some() || Receipt::vacant().is_err()) {
        ipc::status("正在核对已配对的 iPhone 和保留的映像", "neutral", "pause");
        let found = tokio::select! {
            biased;
            _=interrupted(signals)=>return Err(Fault::Denied),
            r=timeout(Duration::from_secs(90),Box::pin(retention::resume(scope, *live)))=>r.map_err(|_|Fault::Expired)??,
        };
        if let Some((record, phone)) = found {
            *live = Some(record);
            return Ok((scope, Some(record), Some(phone)));
        }
        *live = None;
        check()?;
        ipc::status("手机已重启或映像已失效，正在自动恢复", "neutral", "pause");
    }
    if live.is_none() {
        ipc::status("正在连接已配对的 iPhone", "neutral", "pause");
        Receipt::vacant()?;
        let (mut phone, req) = tokio::select! {
            biased;
            _=interrupted(signals)=>return Err(Fault::Denied),
            r=timeout(Duration::from_secs(360),Box::pin(start_image(scope)))=>r.map_err(|_|Fault::Expired)??,
        };
        check()?;
        scope.record()?;
        // 提交前同步落盘。出现中断时，同一个插件下次启动可用独立新连接复核。
        let personal = match &req {
            Install::Existing => {
                // 不重复发现和认证已经核实的同一连接，也不生成卸载回执。
                return Ok((scope, None, Some(phone)));
            }
            Install::Cryptex(_) => None,
            Install::Personalized(prepared) => Some(prepared.fingerprint()),
        };
        let record = Receipt::reserve_for(scope, personal, ipc::local().is_some())?;
        ipc::status(
            "正在临时加载开发者映像，请保持 iPhone 解锁。连接后再复制。",
            if ipc::local().is_some() {
                "upload"
            } else {
                "neutral"
            },
            "pause",
        );
        // 完成落盘后才能加载。若授权变化，中止传输并交给下一轮按原范围复核。
        check()?;
        let loaded = tokio::select! {
            biased;
            _=interrupted(signals)=>false,
            result=bounded_install(Box::pin(send_image(&mut phone,req,record)))=>result,
        };
        if !loaded {
            return Err(Fault::ImageFailed);
        }
        // 预留凭据只能触发恢复检查。确认加载成功后才允许复用当前会话。
        *live = Some(record.confirm()?);
        phone.close().await;
        // 立刻以新隧道复核。尚未公布服务时走短退避，不为每次成功固定等待。
    }
    let record = live.ok_or(Fault::RecoveryPending)?;
    if !record.reusable(scope, ipc::local().is_some()) {
        return Err(Fault::RecoveryPending);
    }
    check()?;
    Ok((scope, Some(record), None))
}
async fn cycle(lan: Lan, signals: &Signals, live: &mut Option<Receipt>) -> Result<()> {
    let warm = live.is_some();
    let (scope, record, existing) = ensure_image(lan, signals, live).await?;
    if warm {
        ipc::status("正在复核已加载映像与手机身份", "neutral", "pause");
    } else {
        ipc::status("正在核对设备和剪贴板服务", "neutral", "pause");
    }
    tokio::select! {
        biased;
        _=interrupted(signals)=>Err(Fault::Denied),
        r=Box::pin(stream(scope,record,existing,signals))=>r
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
        Fault::Incompatible => "请确认手机已开启开发者模式",
        Fault::InvalidRelease => "未能确认 iOS 系统版本，请解锁后重连",
        Fault::LegacyRelease => "此无线开发连接需要 iOS 17 或更高版本",
        Fault::UnsupportedServices => "手机未公布所需开发服务，未加载映像",
        Fault::HardwareMismatch => "没有适用于这部 iPhone 的开发映像，请检查更新",
        Fault::AssetDownload if ipc::local().is_none() => {
            "资源下载失败，请检查网络或用本机 LocalImages 包"
        }
        Fault::AssetDownload => "开发资源下载失败，请检查 GitHub 连接后重试",
        Fault::AssetMismatch => "开发资源或清单校验失败，未使用该文件",
        Fault::TicketRejected => "Apple 未批准本次映像签名，请检查系统与映像兼容性",
        Fault::ExistingImage => "检测到已有的开发者映像，未改动。请先结束其他调试会话",
        Fault::NeedsAssets => "无法读写开发资源，请检查本机缓存目录和可用空间",
        Fault::InUse => "已有会话，请先停止其他 AirClip 实例",
        Fault::WirelessBinding if ipc::local().is_some() => "当前网络不可用，等待网络恢复",
        Fault::WirelessBinding => "当前网络不可用，等待 NekoDrop 更新网络",
        Fault::Trust | Fault::WrongPhone => "无法核对手机身份。请检查配对，记录未被覆盖",
        Fault::Locked | Fault::LockUnknown => "等待两端解锁",
        Fault::Offline | Fault::Disconnected | Fault::Expired => "等待同一局域网内的已配对 iPhone",
        Fault::RecoveryPending if ipc::local().is_some() => {
            "映像状态待确认。请保持手机解锁，若持续异常请重启手机"
        }
        Fault::RecoveryPending => "待复核映像，请在原网络解锁手机。无法恢复时请重启手机后重试",
        Fault::ClipboardMissing | Fault::ClipboardOpen => "剪贴板服务未就绪，请检查两端状态",
        Fault::SessionSpent => "临时映像已消失，正在重新核对",
        Fault::ImageFailed => "临时映像准备失败，请检查开发者模式与 Apple 连接",
        Fault::Denied => "授权或桌面状态发生变化，已暂停",
        _ => "连接未完成，请稍后再试",
    }
}
fn cleanup(lan: Lan, live: Option<Receipt>) -> Result<()> {
    let record = Receipt::read()?;
    // 仅保留旧插件宿主的清理约定。桌面版只能从显式解除配对或卸载路径释放映像。
    let plan = gate::plan();
    if ipc::local().is_some() || record.interface != lan.index || plan.network.lan() != Some(lan) {
        return Err(Fault::RecoveryPending);
    }
    ipc::status("已停止同步，正在卸载并复核临时映像", "neutral", "");
    recovery::finish_on(live, None, || {
        gate::plan() == plan && !plan.radio && interactive().is_ok() && ipc::local().is_none()
    })
}
fn next_delay(previous: Duration, stable: bool) -> Duration {
    if stable {
        RETRY
    } else {
        (previous * 2).min(MAX_RETRY)
    }
}
#[derive(Default)]
struct Retry {
    failures: u32,
    missing: u8,
    installs: u8,
    downloads: u8,
    locked: bool,
    saw_absent: bool,
}
#[derive(Debug, PartialEq, Eq)]
enum Response {
    Pause,
    Recover,
    Retry(Duration),
}

impl Retry {
    fn after_desktop(&mut self, code: Fault, online: Option<Duration>) -> Response {
        // 其他工具的映像、手机启动中或服务未就绪都只等待。绝不为加速重连而卸载。
        match (code, self.after(code, online)) {
            (Fault::SessionSpent, Response::Pause) => Response::Retry(MAX_RETRY),
            (Fault::SessionSpent, _) => Response::Retry(Duration::from_millis(900)),
            (
                Fault::ClipboardMissing | Fault::RecoveryPending | Fault::ExistingImage,
                Response::Pause | Response::Recover,
            ) => Response::Retry(MAX_RETRY),
            (_, response) => response,
        }
    }

    fn after(&mut self, code: Fault, online: Option<Duration>) -> Response {
        // 冷启动耗时不计作稳定连接，避免长时间离线后仍按最高频率重试。
        if let Some(age) = online {
            self.installs = 0;
            self.missing = 0;
            self.downloads = 0;
            if age >= Duration::from_secs(5) {
                self.failures = 0;
            }
        }
        // 设备在刚完成上传与服务可用之间可能短暂返回空清单。保留所有权凭据，以新连接复核一次。
        let locked = matches!(code, Fault::Locked | Fault::LockUnknown);
        if self.locked != locked {
            self.failures = 0;
            self.locked = locked;
        }
        let absent = code == Fault::SessionSpent;
        let previous = std::mem::replace(&mut self.saw_absent, absent);
        if absent && !previous {
            return Response::Retry(Duration::from_millis(900));
        }
        match code {
            Fault::ExistingImage
            | Fault::NeedsAssets
            | Fault::Trust
            | Fault::WrongPhone
            | Fault::Incompatible
            | Fault::InvalidRelease
            | Fault::LegacyRelease
            | Fault::UnsupportedServices
            | Fault::HardwareMismatch
            | Fault::AssetMismatch
            | Fault::TicketRejected
            | Fault::Internal => return Response::Pause,
            Fault::AssetDownload => {
                // 只重试可恢复的下载错误，签名拒绝、身份不匹配和摘要错误都不重试。
                self.downloads = self.downloads.saturating_add(1);
                return match self.downloads {
                    1 => Response::Retry(Duration::from_secs(4)),
                    2 => Response::Retry(Duration::from_secs(20)),
                    _ => Response::Pause,
                };
            }
            Fault::RecoveryPending => return Response::Recover,
            Fault::ImageFailed | Fault::SessionSpent => {
                // 包括远端重启和载入未确认。仅在独立复核旧回执后允许一次重建。
                self.installs = self.installs.saturating_add(1);
                if self.installs > 1 {
                    return Response::Pause;
                }
                return if code == Fault::SessionSpent {
                    Response::Recover
                } else {
                    Response::Retry(Duration::from_secs(3))
                };
            }
            Fault::ClipboardMissing => {
                self.missing = self.missing.saturating_add(1);
                if self.missing > 5 {
                    return Response::Pause;
                }
            }
            _ => {
                self.missing = 0;
            }
        }
        let ms = 400u64 << self.failures.min(8);
        self.failures = self.failures.saturating_add(1);
        let delay = match code {
            Fault::Locked | Fault::LockUnknown => ms.clamp(1000, 8000),
            Fault::ClipboardMissing => ms.min(4000),
            _ => ms,
        };
        Response::Retry(Duration::from_millis(delay).min(MAX_RETRY))
    }
}

fn work(p: Plan, pending: bool, live: bool, desktop: bool) -> Work {
    // 映像留在手机上无需 Windows 线程值守。插件保持原策略。
    next(p, pending && !desktop, live)
}

fn unlink(plan: Plan) {
    use retention::Release;
    ipc::status("正在核实并释放映像，完成后解除本机配对", "neutral", "");
    let lan = plan.network.lan();
    let result = retention::release(Release::Unpair, lan, || {
        gate::plan() == plan
            && plan.unlink
            && !plan.enabled
            && interactive().is_ok()
            && (lan.is_none() || ipc::local().is_some_and(|h| (h.permitted)()))
    });
    gate::commit(|p| {
        if *p != plan {
            return false;
        }
        p.unlink = false;
        p.generation = p.generation.wrapping_add(1);
        true
    });
    match result {
        Ok(()) => ipc::status("已解除本机配对。手机端的记录可在“开发者”中移除。", "ok", ""),
        Err(Fault::RecoveryPending) => ipc::status(
            "映像状态未确认，已保留配对。请解锁 iPhone，开启同步完成核实后再解除。",
            "warn",
            "",
        ),
        Err(_) => ipc::status(
            "未解除配对。请在可信网络解锁手机后重新操作，原配对已保留。",
            "warn",
            "",
        ),
    }
}

/// 返回 true 表示桌面入口可立即释放工作线程，包括保留映像的暂停状态。
pub fn serve() -> bool {
    let mut live = None;
    let mut epoch = 0;
    let mut wait = RETRY;
    let mut paused_after_error = None;
    let mut grant = false;
    let mut retry = Retry::default();
    let mut guard = None;
    loop {
        let p = gate::plan();
        if p.exit {
            break;
        }
        let desktop = ipc::local().is_some();
        if desktop && p.unlink {
            drop(guard.take());
            unlink(p);
            return true;
        }
        if epoch != p.generation {
            epoch = p.generation;
            wait = RETRY;
            grant = false;
            retry = Retry::default();
            paused_after_error = None;
        }
        let pending = live.is_some() || Receipt::vacant().is_err();
        let step = work(
            p,
            pending,
            live.is_some() && paused_after_error.is_none(),
            desktop,
        );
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
                if ipc::local().is_some() && (!p.enabled || p.paused) {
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
            && (desktop || !pending)
        {
            ipc::status(reason, "warn", "retry");
            drop(guard.take());
            gate::wait(p, None);
            continue;
        }
        if ipc::local().is_some_and(|h| !(h.permitted)()) {
            drop(guard.take());
            ipc::status("等待桌面解锁或可信网络恢复", "neutral", "");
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
                ipc::status("正在等待可信局域网以核实临时映像", "warn", "retry")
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
            if desktop || !pending {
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
                if ipc::local().is_some() {
                    return true;
                }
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
            // 清理前保留当前进程的映像归属依据，授权恢复之前始终不发起新的同步。
            continue;
        }
        grant = true;
        bridge::attach(0);
        let Ok(rt) = abi::runtime() else { break };
        let allow_new = ipc::local().is_none() || gate::take_enrollment(p);
        if vault::path().ok().and_then(|f| f.try_exists().ok()) == Some(false) {
            if pending {
                gate::cancel_active();
                live = None;
                paused_after_error = Some(issue(Fault::Trust));
                continue;
            }
            if !allow_new {
                gate::cancel_active();
                paused_after_error = Some("尚未配对，点击「重新配对」开始新配对");
                continue;
            }
            let outcome = rt.block_on(Box::pin(enroll_one(lan, &signals)));
            if outcome.is_err() {
                gate::cancel_active();
                paused_after_error = Some("配对未完成或已取消。请解锁手机后重试");
                continue;
            }
        }
        let result = rt.block_on(Box::pin(cycle(lan, &signals, &mut live)));
        gate::cancel_active();
        drop(rt);
        if gate::plan() != p {
            continue;
        }
        if let Some(reason) = bridge::fault() {
            paused_after_error = Some(reason);
            continue;
        }
        let err = result.err().unwrap_or(Fault::Disconnected);
        let response = if desktop {
            if matches!(err, Fault::SessionSpent | Fault::RecoveryPending) {
                live = None;
            }
            retry.after_desktop(err, bridge::online_for())
        } else {
            retry.after(err, bridge::online_for())
        };
        match response {
            Response::Pause => {
                paused_after_error = Some(issue(err));
            }
            Response::Recover => {
                live = None;
            }
            Response::Retry(delay) => {
                if ipc::local().is_some() && delay >= Duration::from_secs(2) {
                    ipc::status(
                        &format!("{} · {} 秒后重试", issue(err), delay.as_secs()),
                        "neutral",
                        "retry",
                    );
                } else {
                    ipc::status(issue(err), "neutral", "retry");
                }
                gate::wait(p, Some(delay));
            }
        }
    }
    false
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::Command;
    #[test]
    fn desktop_never_cleans_on_normal_transitions() {
        for enabled in [false, true] {
            for paused in [false, true] {
                for live in [false, true] {
                    let mut p = Plan::default();
                    p.change(Command::Config(enabled));
                    p.change(Command::Pause(paused));
                    assert_eq!(
                        work(p, true, live, true),
                        if enabled && !paused {
                            Work::Connect
                        } else {
                            Work::Idle
                        }
                    );
                    p.change(Command::Exit);
                    assert_eq!(work(p, true, live, true), Work::Quit);
                }
            }
        }
    }
    #[test]
    fn desktop_rechecks_phone_after_sustained_unavailability() {
        let mut retry = Retry::default();
        for code in [
            Fault::ClipboardMissing,
            Fault::RecoveryPending,
            Fault::ExistingImage,
            Fault::SessionSpent,
        ] {
            for _ in 0..320 {
                assert!(
                    matches!(retry.after_desktop(code, None), Response::Retry(d) if !d.is_zero() && d <= MAX_RETRY)
                );
            }
        }
    }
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
    fn reconnect_is_quick_only_after_success_and_does_not_resign_forever() {
        let mut backoff = Retry::default();
        let first = Response::Retry(Duration::from_millis(400));
        assert_eq!(backoff.after(Fault::Disconnected, None), first);
        for _ in 0..24 {
            backoff.after(Fault::Offline, None);
        }
        assert_eq!(
            backoff.after(Fault::Offline, None),
            Response::Retry(MAX_RETRY)
        );
        assert_eq!(
            backoff.after(Fault::Offline, Some(Duration::from_secs(1))),
            Response::Retry(MAX_RETRY)
        );
        assert_eq!(
            backoff.after(Fault::Offline, Some(Duration::from_secs(6))),
            first
        );
        for f in [
            Fault::Trust,
            Fault::WrongPhone,
            Fault::Incompatible,
            Fault::ExistingImage,
            Fault::NeedsAssets,
        ] {
            assert_eq!(backoff.after(f, None), Response::Pause);
        }
        assert_eq!(
            backoff.after(Fault::SessionSpent, None),
            Response::Retry(Duration::from_millis(900))
        );
        assert_eq!(backoff.after(Fault::SessionSpent, None), Response::Recover);
        assert_eq!(backoff.after(Fault::ImageFailed, None), Response::Pause);
        for _ in 0..5 {
            assert!(matches!(
                backoff.after(Fault::ClipboardMissing, None),
                Response::Retry(_)
            ));
        }
        assert_eq!(
            backoff.after(Fault::ClipboardMissing, None),
            Response::Pause
        );
        assert!(matches!(
            backoff.after(Fault::ImageFailed, Some(Duration::from_secs(22))),
            Response::Retry(_)
        ));
    }
    #[test]
    fn unlock_and_temporary_download_errors_have_separate_budgets() {
        let mut retry = Retry::default();
        for _ in 0..30 {
            retry.after(Fault::Offline, None);
        }
        assert_eq!(
            retry.after(Fault::Locked, None),
            Response::Retry(Duration::from_secs(1))
        );
        for _ in 0..30 {
            retry.after(Fault::Locked, None);
        }
        assert_eq!(
            retry.after(Fault::LockUnknown, None),
            Response::Retry(Duration::from_secs(8))
        );
        assert_eq!(
            retry.after(Fault::Disconnected, None),
            Response::Retry(Duration::from_millis(400))
        );
        for seconds in [4, 20] {
            assert_eq!(
                retry.after(Fault::AssetDownload, None),
                Response::Retry(Duration::from_secs(seconds))
            );
        }
        assert_eq!(retry.after(Fault::AssetDownload, None), Response::Pause);
        for code in [
            Fault::Trust,
            Fault::TicketRejected,
            Fault::AssetMismatch,
            Fault::HardwareMismatch,
        ] {
            assert_eq!(Retry::default().after(code, None), Response::Pause);
        }
    }
    #[test]
    fn existing_image_survives_transient_service_failures() {
        let mut backoff = Retry::default();
        for _ in 0..50 {
            assert!(matches!(
                backoff.after(Fault::ClipboardOpen, None),
                Response::Retry(_)
            ));
        }
        assert_eq!(
            backoff.after(Fault::ClipboardOpen, None),
            Response::Retry(MAX_RETRY)
        );
        assert_eq!(backoff.installs, 0);
        assert!(matches!(
            backoff.after(Fault::SessionSpent, None),
            Response::Retry(_)
        ));
        assert!(matches!(
            backoff.after(Fault::Disconnected, Some(Duration::from_secs(20))),
            Response::Retry(_)
        ));
        assert_eq!(backoff.installs, 0);
    }
    #[tokio::test(start_paused = true)]
    async fn image_progress_keeps_slow_uploads_and_waits_for_verification() {
        use crate::transport::{Upload, UploadStage};
        let upload = Upload::default();
        let mut events = Vec::new();
        let start = tokio::time::Instant::now();
        let task = async {
            for n in 1..=4 {
                sleep(Duration::from_secs(50)).await;
                upload.written(n * 65536);
            }
            sleep(Duration::from_secs(4)).await;
            upload.submitted();
            sleep(Duration::from_secs(6)).await;
            Ok(())
        };
        assert!(bounded_install(upload.supervise(task, |s| events.push(s))).await);
        assert_eq!(start.elapsed(), Duration::from_secs(210));
        assert_eq!(
            events,
            vec![
                UploadStage::Writing(65536),
                UploadStage::Writing(131072),
                UploadStage::Writing(196608),
                UploadStage::Writing(262144),
                UploadStage::Confirming,
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn image_progress_ignores_duplicate_offsets_and_stalls() {
        use crate::transport::Upload;
        let upload = Upload::default();
        upload.written(16384);
        let start = tokio::time::Instant::now();
        let stalled = async {
            loop {
                sleep(Duration::from_secs(1)).await;
                upload.written(16384);
                upload.written(1024);
            }
        };
        assert!(!bounded_install(upload.supervise(stalled, |_| panic!("停滞时不刷新进度"))).await);
        assert_eq!(start.elapsed(), Duration::from_secs(75));
    }

    #[tokio::test(start_paused = true)]
    async fn image_progress_submission_is_not_proof_of_mount() {
        use crate::transport::{Upload, UploadStage};
        let upload = Upload::default();
        let mut events = Vec::new();
        let start = tokio::time::Instant::now();
        let failed = async {
            upload.submitted();
            loop {
                sleep(Duration::from_secs(1)).await;
                upload.written(8192);
            }
        };
        assert!(!bounded_install(upload.supervise(failed, |s| events.push(s))).await);
        assert_eq!(events, vec![UploadStage::Confirming]);
        assert_eq!(start.elapsed(), Duration::from_secs(78));
        assert!(!bounded_install(async { Err("设备拒绝") }).await);
    }

    #[tokio::test(start_paused = true)]
    async fn image_progress_bounds_continuous_trickle_and_aborts_on_drop() {
        use crate::transport::Upload;
        let upload = Upload::default();
        let start = tokio::time::Instant::now();
        let (done, cancelled) = tokio::sync::oneshot::channel::<()>();
        let slow = async {
            let _guard = done;
            for i in 1..=500 {
                sleep(Duration::from_secs(1)).await;
                upload.written(i * 4096);
            }
            Ok(())
        };
        assert!(!bounded_install(upload.supervise(slow, |_| {})).await);
        assert_eq!(start.elapsed(), Duration::from_secs(420));
        assert!(cancelled.await.is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn image_confirmation_waits_for_upload_then_backs_off() {
        use crate::device::State;
        use std::cell::Cell;
        let start = tokio::time::Instant::now();
        let calls = Cell::new(0);
        let (send, received) = tokio::sync::oneshot::channel();
        let confirm = device::observe_upload(received, async || {
            calls.set(calls.get() + 1);
            match calls.get() {
                1 => Err("尚未就绪"),
                2..=4 => Ok(State::Absent),
                _ => Ok(State::TrialVersion),
            }
        });
        let (result, ()) = tokio::join!(confirm, async {
            sleep(Duration::from_secs(35)).await;
            assert_eq!(calls.get(), 0);
            send.send(()).unwrap();
        });
        assert!(result.is_ok());
        assert_eq!(calls.get(), 5);
        assert_eq!(
            start.elapsed(),
            Duration::from_millis(35000 + 1500 + 3000 + 6000 + 12000 + 12000)
        );
        let (send, received) = tokio::sync::oneshot::channel();
        drop(send);
        assert!(
            device::observe_upload(received, async || panic!("上传中断后不能探测"))
                .await
                .is_err()
        );
        let (send, received) = tokio::sync::oneshot::channel();
        send.send(()).unwrap();
        assert!(
            device::observe_upload(received, async || Ok(State::OtherVersion))
                .await
                .is_err()
        );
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
