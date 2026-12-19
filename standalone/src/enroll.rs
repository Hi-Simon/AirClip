// SPDX-License-Identifier: GPL-2.0-only
//! 仅响应 iOS 27 机主在手机上主动发起的配对。一个窗口只接收一条连接。
use crate::{
    Check,
    lan::{Lan, Mdns},
    pin::Dialog,
    vault::{self, Record},
};
use idevice::remote_pairing::{
    PAIRABLE_HOST_SERVICE_TYPE, PairableHost, PairableHostInfo, RpPairingFile, RpPairingSocket,
};
use mdns_sd::{DaemonEvent, ServiceInfo};
use sha2::{Digest, Sha256};
use std::{net::SocketAddr, time::Duration};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::oneshot,
    time::{sleep, timeout},
};
use zeroize::Zeroizing;

pub const NAME: &str = "NekoClip (Windows)";
// 与 idevice_pair 相同的设备类别提示，仅供系统配对界面识别，用户看到的名称明确标注 Windows。
const DISPLAY_MODEL: &str = "Mac17,7";
pub fn identity() -> (RpPairingFile, PairableHostInfo) {
    let mut info = PairableHostInfo::generate(
        if crate::ipc::local().is_some() {
            "NekoClip Desktop (Windows)"
        } else {
            NAME
        },
        DISPLAY_MODEL,
    );
    info.allows_pinless_pairing = false;
    let id = format!("NekoClip-{:x}", Sha256::digest(info.alt_irk));
    let key = RpPairingFile::generate(&id);
    (key, info)
}
fn announcement(
    info: &PairableHostInfo,
    key: &RpPairingFile,
    lan: Lan,
    port: u16,
) -> Check<ServiceInfo> {
    let service_id = &key.identifier;
    let txt = info.mdns_txt_records(service_id);
    let props: Vec<_> = txt.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let mut s = ServiceInfo::new(
        PAIRABLE_HOST_SERVICE_TYPE,
        service_id,
        &format!("nekoclip-{}.local.", &service_id[..8]),
        lan.addresses().as_slice(),
        port,
        &props[..],
    )
    .map_err(|_| "配对服务描述无效")?;
    s.set_interfaces(lan.selectors());
    Ok(s)
}

// iOS 询问锁屏密码时仍跟踪服务。整个验证阶段保留服务注册，停止接收第二个连接。
struct Advertisement {
    mdns: Mdns,
    name: String,
    _v4: TcpListener,
    _v6: Option<TcpListener>,
}
impl Drop for Advertisement {
    fn drop(&mut self) {
        withdraw(&self.mdns, &self.name)
    }
}
async fn inbound(
    lan: Lan,
    info: &PairableHostInfo,
    key: &RpPairingFile,
) -> Check<(TcpStream, Advertisement)> {
    let listener = TcpListener::bind((lan.ip, 51746))
        .await
        .map_err(|_| "无法在当前局域网打开临时配对端口")?;
    let port = listener.local_addr().map_err(|_| "未获得本机端口")?.port();
    let ipv6 = match lan.local6(port) {
        Some(local) => Some(
            TcpListener::bind(local)
                .await
                .map_err(|_| "本地 IPv6 接口绑定失败")?,
        ),
        None => None,
    };
    let mdns = lan.mdns()?;
    let events = mdns.0.monitor().map_err(|_| "mDNS 状态监控失败")?;
    let service = announcement(info, key, lan, port)?;
    let name = service.get_fullname().to_owned();
    mdns.0
        .register(service)
        .map_err(|_| "无法注册无线配对入口")?;
    crate::ipc::pair_waiting();
    let mut answered = false;
    let attempt=timeout(Duration::from_secs(210),async{
        let mut published=false;
        let mut tick=tokio::time::interval(Duration::from_secs(2));
        loop {
            tokio::select!{
                _=tick.tick()=>lan.still_valid()?,
                evt=events.recv_async()=> match evt{
                    Ok(DaemonEvent::Announce(..)) if !published=>{
                        published=true;
                        println!("NekoClip (Windows) 已发布，启用 IPv6 本地链路 {}，等待手机主动配对，最长 210 秒",if ipv6.is_some(){"是"}else{"否"});
                    }
                    Ok(DaemonEvent::Respond(_)) if !answered=>{answered=true;println!("已响应配对服务的 mDNS 查询，等待手机连接");}
                    Ok(DaemonEvent::Error(_))|Ok(DaemonEvent::NameChange(_))|Err(_)=>return Err("局域网发布失败或发生名称冲突"),
                    _=>{}
                },
                client=next_client(&listener,ipv6.as_ref())=>{
                    let (socket,remote)=client.map_err(|_|"无法接收无线配对请求")?;
                    if !lan.permits_socket(remote){return Err("已拒绝来自其他网络或本机的请求")}
                    println!("同一接口收到 {} 连接",if remote.is_ipv4(){"IPv4"}else{"IPv6"});
                    lan.still_valid()?;
                    return Ok(socket)
                }
            }
        }
    }).await;
    let guard = Advertisement {
        mdns,
        name,
        _v4: listener,
        _v6: ipv6,
    };
    if attempt.is_err() && !answered {
        println!("本次未记录到配对服务的查询应答")
    }
    Ok((
        attempt.map_err(|_| "等待超时。已停止配对广播并关闭端口")??,
        guard,
    ))
}
async fn next_client(
    v4: &TcpListener,
    v6: Option<&TcpListener>,
) -> std::io::Result<(TcpStream, SocketAddr)> {
    match v6 {
        None => v4.accept().await,
        Some(listener) => tokio::select! { c=v4.accept()=>c, c=listener.accept()=>c },
    }
}
fn withdraw(mdns: &Mdns, name: &str) {
    if let Ok(rx) = mdns.0.unregister(name) {
        let _ = rx.recv_timeout(Duration::from_millis(100));
    }
}
pub async fn pair(lan: Lan) -> Check<()> {
    vault::vacant()?;
    let (mut key, info) = identity();
    let irk = info.alt_irk;
    let (stream, advertisement) = inbound(lan, &info, &key).await?;
    stream.set_nodelay(true).map_err(|_| "无法配置配对连接")?;
    println!("收到同网段配对连接。保持该入口至本次配对结束，不再接受其他请求");
    let mut host = PairableHost::new(RpPairingSocket::new_device(stream), info);
    let (send, mut receive) = oneshot::channel();
    let peer = {
        let connect = host.accept(&mut key, |code| async move {
            let _ = send.send(Zeroizing::new(code));
        });
        let mut request = Box::pin(connect);
        let pin = timeout(Duration::from_secs(45), async {
            tokio::select! {
                _=&mut request=>Err("对端未进入配对码验证，未保存任何身份"),
                code=&mut receive=>code.map_err(|_|"本地配对提示未就绪")
            }
        })
        .await
        .map_err(|_| "手机没有及时发起配对")??;
        crate::interactive()?;
        let ui = Dialog::show(&pin)?;
        crate::ipc::status(
            "请只在本人的 iPhone 输入电脑显示的 6 位码",
            "neutral",
            "cancel",
        );
        drop(pin);
        println!("配对码仅在当前 Windows 桌面显示。请在本人 iPhone 上输入");
        let mut tick = tokio::time::interval(Duration::from_secs(2));
        let result=timeout(Duration::from_secs(120),async{
            loop{
                ui.pump()?;
                tokio::select!{
                    _=tick.tick()=>lan.still_valid()?,
                    result=&mut request=>return result.map_err(|_|"未完成无线配对，可能是配对码错误、设备取消或连接已过期"),
                    _=sleep(Duration::from_millis(60))=>{}
                }
            }
        }).await.map_err(|_|"手机确认超时，窗口已关闭")??;
        drop(ui);
        result
    };
    println!("手机与电脑完成配对码验证，正在校验本次无线身份");
    let record = Record::create(key, irk, &peer)?;
    drop(peer);
    drop(host);
    lan.still_valid()?;
    crate::interactive()?;
    if !crate::gate::current() {
        return Err("已停止配对");
    }
    record.save()?;
    drop(advertisement);
    println!(
        "手机配对码验证成功。已保存当前用户专属 DPAPI 密文并重新读取校验，配对窗口和连接已关闭"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_static_identifier_no_pinless() {
        let (one, info) = identity();
        let (two, other) = identity();
        assert_ne!(one.identifier, two.identifier);
        assert_ne!(info.alt_irk, other.alt_irk);
        assert!(info.identifier.is_empty());
        assert!(
            info.mdns_txt_records(&one.identifier)
                .iter()
                .any(|(k, v)| k == "identifier" && v == &one.identifier)
        );
        assert!(!info.allows_pinless_pairing);
        assert!(info.name.contains("Windows"));
        assert_eq!(info.model, DISPLAY_MODEL);
    }
}
