// SPDX-License-Identifier: GPL-2.0-only
//! 只订阅本次配对服务。匹配已保存的认证标签后才允许发起连接。
use crate::{Check, lan::Lan, vault::Record};
use idevice::remote_pairing::PeerDevice;
use mdns_sd::{ScopedIp, ServiceEvent};
use std::{
    net::{SocketAddr, SocketAddrV6},
    time::Duration,
};
use tokio::time::{Instant, timeout};

const TYPE: &str = "_remotepairing._tcp.local.";
fn approved(key: &[u8], identifier: Option<&str>, tag: Option<&str>) -> bool {
    match (identifier, tag) {
        (Some(id), Some(tag))
            if (1..=128).contains(&id.len()) && id.is_ascii() && tag.len() == 8 =>
        {
            PeerDevice::validate_auth_tag(key, id, tag)
        }
        _ => false,
    }
}
fn endpoint(lan: Lan, ip: &ScopedIp, port: u16) -> Option<SocketAddr> {
    if port < 1024 {
        return None;
    }
    let addr = match ip {
        ScopedIp::V4(v) if v.interface_ids().iter().any(|i| i.index == lan.index) => {
            SocketAddr::from((*v.addr(), port))
        }
        ScopedIp::V6(v) if v.scope_id().index == lan.index => {
            SocketAddr::V6(SocketAddrV6::new(*v.addr(), port, 0, lan.index))
        }
        _ => return None,
    };
    lan.permits_socket(addr).then_some(addr)
}
pub async fn find(lan: Lan, record: &Record) -> Check<Vec<SocketAddr>> {
    let key = record.key.alt_irk().ok_or("配对未包含发现凭据")?;
    let mdns = lan.mdns()?;
    let events = mdns.0.browse(TYPE).map_err(|_| "无法启动本机无线发现")?;
    let mut matching = false;
    let mut addresses = Vec::new();
    // 未收到匹配广播时由外层做有上限的退避，避免反复维持整段发现窗口。
    let deadline = Instant::now() + Duration::from_secs(7);
    let mut until = deadline;
    while let Ok(Ok(event)) = timeout(
        until.saturating_duration_since(Instant::now()),
        events.recv_async(),
    )
    .await
    {
        if Instant::now() >= until {
            break;
        }
        let ServiceEvent::ServiceResolved(service) = event else {
            continue;
        };
        if !approved(
            key,
            service.get_property_val_str("identifier"),
            service.get_property_val_str("authTag"),
        ) {
            continue;
        }
        matching = true;
        for addr in service.get_addresses() {
            if let Some(address) = endpoint(lan, addr, service.get_port())
                && !addresses.contains(&address)
                && addresses.len() < 4
            {
                addresses.push(address);
            }
        }
        // 同时拿到两族地址时立即建立连接。只有 IPv6 时短暂等待优先使用的 IPv4。
        if !addresses.is_empty() {
            let v4 = addresses.iter().any(SocketAddr::is_ipv4);
            if v4 && addresses.iter().any(SocketAddr::is_ipv6) {
                break;
            }
            let grace = if v4 { 70 } else { 240 };
            until = until.min(Instant::now() + Duration::from_millis(grace));
        }
    }
    let _ = mdns.0.stop_browse(TYPE);
    if !matching {
        return Err("未收到匹配本次配对的无线服务声明，未连接任何设备");
    }
    if addresses.is_empty() {
        return Err("已匹配无线配对，但没有同一网卡的可用局域网地址");
    }
    lan.still_valid()?;
    addresses.sort_by_key(SocketAddr::is_ipv6);
    Ok(addresses)
}

#[cfg(test)]
mod tests {
    use super::*;
    use idevice::remote_pairing::{PairableHostInfo, RpPairingFile};
    fn identity() -> (RpPairingFile, PairableHostInfo) {
        (
            RpPairingFile::generate("test"),
            PairableHostInfo::generate("offline", "test"),
        )
    }
    #[test]
    fn unknown_peers_never_qualify() {
        let (key, info) = identity();
        let (_, other) = identity();
        let props = info.mdns_txt_records(&key.identifier);
        let tag = props
            .iter()
            .find(|(k, _)| k == "authTag")
            .map(|(_, v)| v.as_str());
        let name = Some(key.identifier.as_str());
        assert!(approved(&info.alt_irk, name, tag));
        assert!(!approved(&other.alt_irk, name, tag));
        assert!(!approved(&info.alt_irk, Some("other"), tag));
        assert!(!approved(&info.alt_irk, Some(""), tag));
        assert!(!approved(&info.alt_irk, name, None));
        assert!(!approved(&info.alt_irk, None, tag));
        assert!(!approved(&info.alt_irk, name, Some("1234")));
    }
}
