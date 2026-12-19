// SPDX-License-Identifier: GPL-2.0-only
//! 新进程独立验证无线配对和受限服务目录。严禁自动转入配对、USB 或读取正文。
use crate::{
    Check, NAME, discover,
    lan::Lan,
    vault::{Record, fingerprint},
};
use idevice::{
    IdeviceSocket, RsdService,
    core_device::PasteboardServiceClient,
    cryptexd::{CryptexdClient, FEATURE_CRYPTEX_INSTALL, FEATURE_READ_IDENTIFIERS},
    lockdown::LockdownClient,
    mobile_image_mounter::ImageMounter,
    remote_pairing::{CdTunnel, RemotePairingClient, RpPairingSocket, tls_psk::tls_psk_handshake},
    rsd::RsdHandshake,
    tcp::adapter::Adapter,
};
use std::{
    net::{IpAddr, Ipv6Addr, SocketAddr},
    time::Duration,
};
use tokio::{
    net::{TcpSocket, TcpStream},
    time::{Instant, timeout},
};

async fn open(lan: Lan, addr: SocketAddr) -> Check<TcpStream> {
    lan.still_valid()?;
    if !lan.permits_socket(addr) || addr.port() < 1024 {
        return Err("目标地址已不符合配对范围");
    }
    let (sock, local) = if addr.is_ipv4() {
        (TcpSocket::new_v4(), SocketAddr::from((lan.ip, 0)))
    } else {
        (
            TcpSocket::new_v6(),
            SocketAddr::V6(lan.local6(0).ok_or("IPv6 本地接口已断开")?),
        )
    };
    let sock = sock.map_err(|_| "无法建立本地套接字")?;
    sock.bind(local).map_err(|_| "无法绑定到指定局域网网卡")?;
    let stream = timeout(Duration::from_secs(3), sock.connect(addr))
        .await
        .map_err(|_| "无线连接超时")?
        .map_err(|_| "已配对手机的无线服务当前不可用")?;
    if stream.local_addr().map_err(|_| "无法核对出站接口")?.ip() != local.ip() {
        return Err("无线连接接口改变");
    }
    Ok(stream)
}
fn tunnel_address(raw: &str) -> Check<IpAddr> {
    let ip: Ipv6Addr = raw.parse().map_err(|_| "隧道未提供有效的 IPv6 地址")?;
    if !ip.is_unique_local() && !ip.is_unicast_link_local() {
        return Err("拒绝非本地隧道地址");
    }
    Ok(IpAddr::V6(ip))
}
// 发现标记只筛选端点。未认证的初始握手可以省略机型等信息。
fn check_hello(info: &plist::Value, phone: [u8; 32]) -> Check<()> {
    let root = info.as_dictionary().ok_or("无线配对握手应答格式错误")?;
    let Some(peer) = root.get("peerDeviceInfo") else {
        println!("初始握手未公开设备信息，将在加密服务目录中强制匹配配对手机");
        return Ok(());
    };
    let peer = peer.as_dictionary().ok_or("无线配对设备信息格式错误")?;
    if let Some(model) = peer.get("model")
        && !model.as_string().is_some_and(|s| s.starts_with("iPhone"))
    {
        return Err("无线对端机型与配对不符");
    }
    if let Some(value) = peer.get("udid") {
        let id = value.as_string().ok_or("无线身份类型不符")?;
        if !id.is_empty() && fingerprint(id)? != phone {
            return Err("无线握手身份与配对时不匹配");
        }
    }
    Ok(())
}
fn bind(rsd: &RsdHandshake, phone: [u8; 32]) -> Check<()> {
    let id = rsd
        .properties
        .get("UniqueDeviceID")
        .and_then(plist::Value::as_string)
        .ok_or("服务目录未提供手机身份，停止")?;
    if rsd
        .properties
        .get("ProductType")
        .is_some_and(|s| !s.as_string().is_some_and(|v| v.starts_with("iPhone")))
    {
        return Err("服务目录中的设备类型与配对不符");
    }
    if fingerprint(id)? != phone {
        return Err("服务目录与主动配对的手机不符，停止");
    }
    Ok(())
}
fn report(rsd: &RsdHandshake) {
    let image = rsd
        .services
        .get(CryptexdClient::<IdeviceSocket>::rsd_service_name().as_ref());
    let exhibits = |name: &str| {
        image
            .and_then(|s| s.features.as_ref())
            .is_some_and(|v| v.iter().any(|s| s == name))
    };
    let board = rsd
        .services
        .get(PasteboardServiceClient::<IdeviceSocket>::rsd_service_name().as_ref());
    let flag = |ok: bool| if ok { "是" } else { "否" };
    println!(
        "与配对手机身份一致。目录声明开发映像服务 {}，临时安装相关功能 {}，签名标识查询功能 {}",
        flag(image.is_some()),
        flag(exhibits(FEATURE_CRYPTEX_INSTALL)),
        flag(exhibits(FEATURE_READ_IDENTIFIERS))
    );
    println!(
        "无线目录声明系统剪贴板服务 {}，RemoteXPC {}。未调用任何剪贴板或映像操作",
        flag(board.is_some()),
        flag(board.is_some_and(|s| s.uses_remote_xpc))
    );
}
pub type Control = RemotePairingClient<RpPairingSocket<TcpStream>>;
pub struct Link {
    pub control: Control,
    pub net: idevice::tcp::handle::AdapterHandle,
    pub rsd: RsdHandshake,
}
async fn inspect(lan: Lan, record: &mut Record, targets: Vec<SocketAddr>) -> Check<Link> {
    let mut connected = None;
    for addr in targets {
        if let Ok(s) = open(lan, addr).await {
            connected = Some((addr, s));
            break;
        }
    }
    let (mut addr, s) = connected.ok_or("已匹配无线标记，但未能通过指定局域网连接手机")?;
    let mut client = RemotePairingClient::new(RpPairingSocket::new(s), NAME);
    let info = client
        .attempt_pair_verify()
        .await
        .map_err(|_| "已连接无线服务，但远程配对握手失败")?;
    check_hello(&info, record.phone)?;
    client
        .validate_pairing(&mut record.key)
        .await
        .map_err(|_| "手机未认可配对，未尝试重新配对")?;
    println!("已有配对的验证请求收到成功响应，未再次输码");
    let port = client
        .create_tcp_listener()
        .await
        .map_err(|_| "手机未返回加密隧道端口")?;
    addr.set_port(port);
    let s = open(lan, addr).await?;
    let key = client.encryption_key();
    if key.len() != 32 || key.iter().all(|c| *c == 0) {
        return Err("临时会话密钥无效");
    }
    let tls = tls_psk_handshake(s, key)
        .await
        .map_err(|_| "无线 TLS 握手验证失败，已终止")?;
    let channel = CdTunnel::handshake(tls)
        .await
        .map_err(|_| "手机未能建立开发连接")?;
    let client_ip = tunnel_address(&channel.info.client_address)?;
    let server_ip = tunnel_address(&channel.info.server_address)?;
    let mtu = channel.info.mtu;
    let rsd_port = channel.info.server_rsd_port;
    if mtu < 1280 || client_ip == server_ip || rsd_port == 0 {
        return Err("隧道参数无效");
    }
    println!("无线开发连接完成 TLS 及隧道握手");
    let mut adapter = Adapter::new(Box::new(channel.into_inner()), client_ip, server_ip);
    adapter.set_mss(usize::from(mtu.min(8192)) - 60);
    let mut net = adapter.to_async_handle();
    let rsd = RsdHandshake::new(
        net.connect(rsd_port)
            .await
            .map_err(|_| "无法连接无线服务目录")?,
    )
    .await
    .map_err(|_| "无线服务目录握手失败")?;
    bind(&rsd, record.phone)?;
    lan.still_valid()?;
    Ok(Link {
        control: client,
        net,
        rsd,
    })
}
pub async fn connect(lan: Lan, record: &mut Record) -> Check<Link> {
    let targets = discover::find(lan, record).await?;
    timeout(
        Duration::from_secs(27),
        Box::pin(inspect(lan, record, targets)),
    )
    .await
    .map_err(|_| "无线开发连接超时")?
}
pub async fn lock(link: &mut Link) -> Check<LockdownClient> {
    LockdownClient::connect_rsd(&mut link.net, &mut link.rsd)
        .await
        .map_err(|_| "无法建立受信任无线锁屏状态会话")
}
pub async fn guard(lan: Lan) -> Check<()> {
    let mut record = Record::load()?;
    let mut link = Box::pin(connect(lan, &mut record)).await?;
    let yes = |v| if v { "是" } else { "否" };
    println!(
        "无线目录声明受信任的设备状态接口 {}，挂载核实接口 {}",
        yes(link
            .rsd
            .services
            .contains_key(LockdownClient::rsd_service_name().as_ref())),
        yes(link
            .rsd
            .services
            .contains_key(ImageMounter::rsd_service_name().as_ref()))
    );
    let mut client = lock(&mut link).await?;
    let locked = client
        .get_value(Some("PasswordProtected"), None)
        .await
        .ok()
        .and_then(|v| v.as_boolean());
    println!(
        "手机状态为{}",
        match locked {
            Some(true) => "锁定，所有映像与剪贴板操作暂停",
            Some(false) => "已解锁",
            None => "无法确认，停止操作",
        }
    );
    if locked != Some(false) {
        return Err("手机尚未确认解锁，已停止");
    }
    let id = client
        .get_value(Some("UniqueDeviceID"), None)
        .await
        .map_err(|_| "未取得设备会话身份")?;
    if id.as_string().and_then(|v| fingerprint(v).ok()) != Some(record.phone) {
        return Err("设备状态通道无法核对本人手机");
    }
    let release = client
        .get_value(Some("ProductVersion"), None)
        .await
        .map_err(|_| "无法核实设备版本")?;
    let mode = client
        .get_value(
            Some("DeveloperModeStatus"),
            Some("com.apple.security.mac.amfi"),
        )
        .await
        .ok()
        .and_then(|v| v.as_boolean());
    println!(
        "受信任设备状态通道身份匹配，系统为目标版本 {}，开发者模式开启 {}",
        yes(release.as_string() == Some("27.2.1")),
        yes(mode == Some(true))
    );
    if release.as_string() != Some("27.2.1") || mode != Some(true) {
        return Err("系统版本或开发者状态与本次测试要求不符");
    }
    lan.still_valid()?;
    drop(link.control);
    Ok(())
}
pub async fn status(lan: Lan, only_find: bool) -> Check<()> {
    let mut record = Record::load()?;
    let started = Instant::now();
    let targets = discover::find(lan, &record).await?;
    let elapsed = started.elapsed();
    println!(
        "已匹配本次配对的手机无线广播，发现用时 {} 毫秒",
        elapsed.as_millis()
    );
    if only_find {
        return Ok(());
    }
    let link = timeout(
        Duration::from_secs(27),
        Box::pin(inspect(lan, &mut record, targets)),
    )
    .await
    .map_err(|_| "无线状态检查超时，会话已释放")??;
    report(&link.rsd);
    println!(
        "无线目录验证完成，总用时 {} 毫秒",
        started.elapsed().as_millis()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn optional_hello_requires_later_directory_check() {
        let id = "abcdef0123456789abcdef01";
        let phone = fingerprint(id).unwrap();
        let mut root = plist::Dictionary::new();
        assert!(check_hello(&root.clone().into(), phone).is_ok());
        let mut peer = plist::Dictionary::new();
        peer.insert("udid".into(), "123456789012345678901234".into());
        root.insert("peerDeviceInfo".into(), peer.into());
        assert!(check_hello(&root.into(), phone).is_err());
        let mut r = RsdHandshake {
            services: Default::default(),
            properties: Default::default(),
            protocol_version: 1,
            uuid: String::new(),
        };
        assert!(bind(&r, phone).is_err());
        r.properties.insert("UniqueDeviceID".into(), id.into());
        assert!(bind(&r, phone).is_ok());
        assert!(bind(&r, [9; 32]).is_err());
        r.properties.insert("ProductType".into(), "iPad".into());
        assert!(bind(&r, phone).is_err());
    }
    #[test]
    fn reject_global_and_invalid_tunnel_ips() {
        for address in ["", "::1", "::", "2001:db8::2", "127.0.0.1", "ff02::1"] {
            assert!(tunnel_address(address).is_err())
        }
        assert!(tunnel_address("fd00::a").is_ok());
    }
}
