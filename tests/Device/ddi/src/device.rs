// SPDX-License-Identifier: GPL-2.0-only
//! 映像条件检查与短时试验。只有编译时指定的接入点可以构造会话。
pub use super::endpoint::open;
use super::{Check, apple, bundle, endpoint::Endpoint};
use idevice::{
    IdeviceSocket, RsdService,
    core_device::PasteboardServiceClient,
    cryptexd::{
        Cryptex1Assets, CryptexInstallRequest, CryptexdClient, FEATURE_CRYPTEX_INSTALL,
        FEATURE_READ_IDENTIFIERS,
    },
    lockdown::LockdownClient,
    provider::RsdProvider,
    rsd::RsdHandshake,
    xpc::Dictionary,
};
use plist::Value;
use std::{path::Path, time::Duration};
use tokio::time::timeout;
use zeroize::Zeroizing;

#[path = "personalized.rs"]
pub(crate) mod personalized;

type Image = CryptexdClient<IdeviceSocket>;
type Board = PasteboardServiceClient<IdeviceSocket>;
pub type Phone = [u8; 32];

#[derive(Debug, PartialEq, Eq, Copy, Clone)]
pub enum State {
    Absent,
    TrialVersion,
    OtherVersion,
}

// 先等本地所有上传流写完。无回复时只读设备登记状态，主请求返回时由调用方停止这项复核。
pub(crate) async fn observe_upload(
    uploaded: tokio::sync::oneshot::Receiver<()>,
    mut state: impl AsyncFnMut() -> Check<State>,
) -> Check<()> {
    uploaded.await.map_err(|_| "映像上传中断")?;
    let mut delay = Duration::from_millis(1500);
    loop {
        tokio::time::sleep(delay).await;
        match timeout(Duration::from_secs(4), state()).await {
            Ok(Ok(State::TrialVersion)) => return Ok(()),
            Ok(Ok(State::OtherVersion)) => return Err("出现其他版本，停止本次加载"),
            _ => delay = (delay * 2).min(Duration::from_secs(12)),
        }
    }
}

fn classify(data: &Value) -> Check<State> {
    let entries = data
        .as_dictionary()
        .and_then(|d| d.get("remote-cryptex-array"))
        .and_then(Value::as_array)
        .ok_or("无法判定 Cryptex 在场情况")?;
    let mut found = State::Absent;
    for item in entries {
        let d = item.as_dictionary().ok_or("映像清单有无效项")?;
        if d.get("remote-cryptex-identifier")
            .and_then(Value::as_string)
            .ok_or("映像缺少标记")?
            != bundle::ID
        {
            continue;
        }
        if found != State::Absent {
            return Err("发现多个开发者映像，停止操作");
        }
        let ver = d
            .get("remote-cryptex-version")
            .and_then(Value::as_string)
            .ok_or("开发者映像版本未知")?;
        found = if ver == bundle::VERSION {
            State::TrialVersion
        } else {
            State::OtherVersion
        };
    }
    Ok(found)
}

pub struct Session<N: RsdProvider> {
    pub phone: Phone,
    pub(crate) link: Endpoint,
    pub(crate) lock: LockdownClient,
    pub(crate) net: N,
    pub(crate) rsd: RsdHandshake,
}

pub(crate) async fn unlocked(lock: &mut LockdownClient) -> Check<()> {
    if lock
        .get_value(Some("PasswordProtected"), None)
        .await
        .ok()
        .and_then(|v| v.as_boolean())
        != Some(false)
    {
        return Err("手机已锁屏或无法核实解锁状态，停止");
    }
    Ok(())
}

pub(crate) async fn verify(lock: &mut LockdownClient) -> Check<()> {
    unlocked(lock).await?;
    if !developer_enabled(lock).await? {
        return Err("手机开发者模式未确认开启");
    }
    Ok(())
}

// 不用系统版本号推断服务能力。未拿到有效应答和明确关闭分开处理。
pub(crate) async fn developer_enabled(lock: &mut LockdownClient) -> Check<bool> {
    lock.get_value(
        Some("DeveloperModeStatus"),
        Some("com.apple.security.mac.amfi"),
    )
    .await
    .map_err(|_| "无法核对开发者模式")?
    .as_boolean()
    .ok_or("开发者模式响应无效")
}

pub(crate) const OCCUPIED: &str = "已有开发者映像或剪贴板服务，保持原状";
fn can_install(install: bool, identifiers: bool) -> bool {
    install && identifiers
}

impl<N: RsdProvider> Session<N> {
    async fn image(&mut self) -> Check<Image> {
        Image::connect_rsd(&mut self.net, &mut self.rsd)
            .await
            .map_err(|_| "未能连接映像服务")
    }
    pub async fn state(&mut self) -> Check<State> {
        let list = self
            .image()
            .await?
            .invoke("copy-installed", Dictionary::new())
            .await
            .map_err(|_| "读取映像清单失败")?
            .ok_or("映像清单缺失")?;
        classify(&list)
    }
    pub async fn mounted(&mut self) -> Check<bool> {
        let items = self
            .link
            .mounter(&mut self.lock, &mut self.net, &mut self.rsd)
            .await?
            .copy_devices()
            .await
            .map_err(|_| "系统映像挂载状态未知")?;
        for item in &items {
            let row = item.as_dictionary().ok_or("映像条目格式未知")?;
            let kind = row.get("DiskImageType").and_then(Value::as_string);
            let path = row.get("MountPath").and_then(Value::as_string);
            if matches!(kind, Some("Personalized" | "Developer"))
                || path == Some("/System/Developer")
            {
                if row.get("IsMounted").and_then(Value::as_boolean) != Some(false) {
                    return Ok(true);
                }
            } else if kind.is_none() && path.is_none() {
                return Err("无法归类已有挂载，未操作");
            }
        }
        Ok(false)
    }
    fn advertised(&self, name: &str) -> bool {
        self.rsd
            .services
            .get(Image::rsd_service_name().as_ref())
            .and_then(|s| s.features.as_ref())
            .is_some_and(|features| features.iter().any(|f| f == name))
    }
    pub fn board_visible(&self) -> bool {
        self.rsd
            .services
            .contains_key(Board::rsd_service_name().as_ref())
    }
    pub fn report(&self) {
        let matches = self
            .rsd
            .services
            .keys()
            .filter(|k| {
                let name = k.to_ascii_lowercase();
                name.contains("pasteboard") || name.contains("clipboard")
            })
            .count();
        let yes = |b| if b { "是" } else { "否" };
        if let Some(entry) = self.rsd.services.get(Board::rsd_service_name().as_ref()) {
            let flag = entry.features.as_ref().is_some_and(|f| {
                f.iter()
                    .any(|x| x == "com.apple.coredevice.feature.pasteboard")
            });
            println!(
                "剪贴板服务声明 RemoteXPC {}，包含剪贴板功能标识 {}",
                yes(entry.uses_remote_xpc),
                yes(flag)
            );
        }
        println!(
            "开发服务声明支持映像加载 {}，支持签名标识查询 {}，剪贴板服务 {}，同类服务数 {matches}",
            yes(self.advertised(FEATURE_CRYPTEX_INSTALL)),
            yes(self.advertised(FEATURE_READ_IDENTIFIERS)),
            yes(self.board_visible())
        );
    }
    pub async fn handshake(&mut self) -> Check<bool> {
        if !self.board_visible() {
            return Ok(false);
        }
        unlocked(&mut self.lock).await?;
        let board = self
            .rsd
            .services
            .get(Board::rsd_service_name().as_ref())
            .ok_or("剪贴板服务不存在")?;
        if !board.uses_remote_xpc {
            return Err("剪贴板服务未声明 RemoteXPC");
        }
        let port = board.port;
        timeout(Duration::from_secs(9), async {
            let stream = self
                .net
                .connect_to_service_port(port)
                .await
                .map_err(|_| "无法连接已公布的剪贴板服务")?;
            super::transport::board_handshake(stream).await
        })
        .await
        .map_err(|_| "剪贴板握手超时")??;
        println!("剪贴板服务返回连接设置及确认帧。已立即断开，未请求元数据或正文");
        Ok(true)
    }
    pub(crate) fn install_supported(&self) -> bool {
        can_install(
            self.advertised(FEATURE_CRYPTEX_INSTALL),
            self.advertised(FEATURE_READ_IDENTIFIERS),
        )
    }
    pub async fn preconditions(&mut self) -> Check<()> {
        unlocked(&mut self.lock).await?;
        if self.board_visible() || self.state().await? != State::Absent || self.mounted().await? {
            return Err(OCCUPIED);
        }
        if !self.install_supported() {
            return Err("设备未明确声明此开发映像所需的功能，未请求签名");
        }
        Ok(())
    }
    pub async fn prepare(
        &mut self,
        dir: &Path,
        assets: Cryptex1Assets,
    ) -> Check<CryptexInstallRequest> {
        self.prepare_authorized(dir, assets, || Ok(())).await
    }
    pub async fn prepare_authorized(
        &mut self,
        dir: &Path,
        assets: Cryptex1Assets,
        before_sign: impl FnOnce() -> Check<()>,
    ) -> Check<CryptexInstallRequest> {
        self.prepare_guarded(dir, assets, before_sign, || Ok(()))
            .await
    }
    pub async fn prepare_guarded(
        &mut self,
        dir: &Path,
        assets: Cryptex1Assets,
        before_sign: impl FnOnce() -> Check<()>,
        still_allowed: impl Fn() -> Check<()>,
    ) -> Check<CryptexInstallRequest> {
        self.preconditions().await?;
        let ids = self
            .image()
            .await?
            .read_personalization_identifiers()
            .await
            .map_err(|_| "未能取得签名所需的硬件标记")?;
        let domain = assets.nonce_domain().map_err(|_| "清单签名域异常")?;
        let nonce = Zeroizing::new(
            self.image()
                .await?
                .cryptex_nonce(domain)
                .await
                .map_err(|_| "签名随机数请求未通过")?,
        );
        unlocked(&mut self.lock).await?;
        before_sign()?;
        let ticket = apple::sign(dir, &assets, &ids, &nonce, still_allowed).await?;
        let props = assets.cryptex1_properties().map_err(|_| "映像属性不完整")?;
        let mut req = CryptexInstallRequest::new(
            assets.image,
            assets.trustcache,
            ticket,
            assets.info,
            assets.volumehash,
            props,
        );
        // 仅尝试临时模式。这两个值在 idevice 0.1.68 中共用编码路径，必须都设为零。
        req.persistence = 0;
        req.nonce_persistence = 0;
        Ok(req)
    }
    pub async fn load(&mut self, request: CryptexInstallRequest) -> Check<()> {
        self.load_observed(request, |_| {}).await
    }
    pub(crate) async fn load_observed(
        &mut self,
        request: CryptexInstallRequest,
        notify: impl FnMut(super::transport::UploadStage),
    ) -> Check<()> {
        if request.persistence != 0 || request.nonce_persistence != 0 {
            return Err("本轮不允许持久加载");
        }
        unlocked(&mut self.lock).await?;
        println!("正向手机提交指定开发者映像，由手机验签，临时模式");
        let service = self
            .rsd
            .services
            .get(Image::rsd_service_name().as_ref())
            .ok_or("没有开发者映像服务")?;
        let socket = self
            .net
            .connect_to_service_port(service.port)
            .await
            .map_err(|_| "无法连接映像加载服务")?;
        let (sent, uploaded) = tokio::sync::oneshot::channel();
        let attempt = super::transport::submit(socket, request, sent, notify);
        // 等所有上传流写完才开始核实，不和上传争用隧道。核实期间仍持续接收主请求应答。
        let confirm = observe_upload(uploaded, async || self.state().await);
        tokio::select! {
            biased;
            result = Box::pin(attempt) => result,
            result = Box::pin(confirm) => result,
        }
    }
    pub async fn remove(&mut self) -> Check<()> {
        unlocked(&mut self.lock).await?;
        if self.state().await? != State::TrialVersion {
            return Err("版本变化，不执行卸载");
        }
        self.image()
            .await?
            .uninstall(bundle::ID, Some(bundle::VERSION))
            .await
            .map_err(|_| "手机未确认卸载开发者映像")?;
        println!("手机已确认卸载本次开发者映像");
        Ok(())
    }
    pub async fn close(mut self) {
        self.link.finish(&mut self.lock).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn installation_requires_both_features_regardless_of_os_label() {
        for a in [true, false] {
            for b in [true, false] {
                assert_eq!(can_install(a, b), a && b);
            }
        }
    }
    fn versions(versions: &[&str]) -> Value {
        let mut reply = plist::Dictionary::new();
        let rows = versions
            .iter()
            .map(|v| {
                let mut d = plist::Dictionary::new();
                d.insert("remote-cryptex-identifier".into(), bundle::ID.into());
                d.insert("remote-cryptex-version".into(), Value::String((*v).into()));
                d.into()
            })
            .collect();
        reply.insert("remote-cryptex-array".into(), Value::Array(rows));
        reply.into()
    }
    #[test]
    fn require_exact_single_image() {
        assert_eq!(classify(&versions(&[])), Ok(State::Absent));
        assert_eq!(
            classify(&versions(&[bundle::VERSION])),
            Ok(State::TrialVersion)
        );
        assert_eq!(classify(&versions(&["27.2.52.1"])), Ok(State::OtherVersion));
        assert!(classify(&versions(&[bundle::VERSION, bundle::VERSION])).is_err());
        assert!(classify(&Value::String("unknown".into())).is_err());
    }
}
