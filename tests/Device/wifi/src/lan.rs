// SPDX-License-Identifier: GPL-2.0-only
//! 只用机主选择的单张局域网接口。不会枚举其他服务或扫描网络。
use crate::Check;
use if_addrs::{IfAddr, get_if_addrs};
use mdns_sd::{IfKind, ServiceDaemon};
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6},
    time::Duration,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Lan {
    pub ip: Ipv4Addr,
    pub v6: Option<Ipv6Addr>,
    pub(crate) prefix: u8,
    pub index: u32,
}
impl Lan {
    pub fn choose(index: u32) -> Check<Self> {
        if index == 0 {
            return Err("请选择本机局域网接口");
        }
        let interfaces = get_if_addrs().map_err(|_| "无法核对局域网接口")?;
        Self::from_inventory(index, &interfaces)
    }
    // 解析调用方的一次快照，避免在匹配地址与核实网卡之间第二次枚举时混用网络。
    pub(crate) fn from_inventory(index: u32, interfaces: &[if_addrs::Interface]) -> Check<Self> {
        if index == 0 {
            return Err("无本机局域网接口");
        }
        let v6 = interfaces.iter().find_map(|dev| match &dev.addr {
            IfAddr::V6(a)
                if dev.index == Some(index) && dev.is_oper_up() && a.ip.is_unicast_link_local() =>
            {
                Some(a.ip)
            }
            _ => None,
        });
        let mut lans = interfaces.iter().filter_map(|dev| {
            if dev.index != Some(index) || !dev.is_oper_up() || dev.is_loopback() {
                return None;
            }
            match &dev.addr {
                IfAddr::V4(v) if v.ip.is_private() && (8..=30).contains(&v.prefixlen) => {
                    Some(Self {
                        ip: v.ip,
                        v6,
                        prefix: v.prefixlen,
                        index,
                    })
                }
                _ => None,
            }
        });
        let lan = lans.next().ok_or("所选网卡没有可用的家庭局域网地址")?;
        if lans.next().is_some() {
            return Err("所选网卡对应多个局域网地址，已停止");
        }
        if interfaces.iter().any(|i| {
            i.index != Some(index)
                && i.is_oper_up()
                && !i.is_loopback()
                && matches!(&i.addr,IfAddr::V4(a) if a.ip==lan.ip)
        }) {
            return Err("多张网卡共用同一地址，无法确定本次连接");
        }
        Ok(lan)
    }
    pub fn still_valid(&self) -> Check<()> {
        if Self::choose(self.index)? != *self {
            return Err("网络在试验中改变，已停止");
        }
        Ok(())
    }
    pub fn permits(&self, peer: Ipv4Addr) -> bool {
        let local = u32::from(self.ip);
        let remote = u32::from(peer);
        let mask = u32::MAX << (32 - self.prefix);
        peer.is_private()
            && local != remote
            && local & mask == remote & mask
            && remote & !mask != 0
            && remote & !mask != !mask
    }
    pub fn permits_socket(&self, peer: SocketAddr) -> bool {
        match peer {
            SocketAddr::V4(addr) => self.permits(*addr.ip()),
            SocketAddr::V6(addr) => self.v6.is_some_and(|local| {
                local != *addr.ip()
                    && addr.ip().is_unicast_link_local()
                    && addr.scope_id() == self.index
            }),
        }
    }
    pub fn local6(&self, port: u16) -> Option<SocketAddrV6> {
        self.v6.map(|ip| SocketAddrV6::new(ip, port, 0, self.index))
    }
    pub fn addresses(&self) -> Vec<IpAddr> {
        std::iter::once(IpAddr::V4(self.ip))
            .chain(self.v6.map(IpAddr::V6))
            .collect()
    }
    pub fn selectors(&self) -> Vec<IfKind> {
        self.addresses().into_iter().map(IfKind::Addr).collect()
    }
    pub fn mdns(&self) -> Check<Mdns> {
        self.still_valid()?;
        let mdns = Mdns(ServiceDaemon::new().map_err(|_| "mDNS 启动失败")?);
        mdns.0
            .disable_interface(IfKind::All)
            .map_err(|_| "无法限制服务发现网卡")?;
        for selector in self.selectors() {
            mdns.0
                .enable_interface(selector)
                .map_err(|_| "局域网接口暂不可用")?;
        }
        mdns.0
            .set_service_name_len_max(30)
            .map_err(|_| "无法设置配对服务名长度")?;
        Ok(mdns)
    }
}
pub struct Mdns(pub ServiceDaemon);
impl Drop for Mdns {
    fn drop(&mut self) {
        if let Ok(rx) = self.0.shutdown() {
            let _ = rx.recv_timeout(Duration::from_secs(1));
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scope_is_only_selected_lan() {
        let lan = Lan {
            ip: Ipv4Addr::new(192, 168, 1, 7),
            v6: Some("fe80::2".parse().unwrap()),
            prefix: 24,
            index: 42,
        };
        for addr in [
            "192.168.1.0",
            "192.168.1.255",
            "192.168.1.7",
            "192.168.2.77",
            "127.0.0.1",
            "224.0.0.251",
            "8.8.8.8",
        ] {
            assert!(!lan.permits(addr.parse().unwrap()))
        }
        assert!(lan.permits("192.168.1.44".parse().unwrap()));
        for addr in [
            "[fe80::2%42]:9",
            "[fe80::11%3]:9",
            "[2001:db8::1%42]:9",
            "[::1]:9",
        ] {
            assert!(!lan.permits_socket(addr.parse().unwrap()))
        }
        assert!(lan.permits_socket("[fe80::11%42]:9090".parse().unwrap()));
        assert!(Lan::choose(0).is_err());
    }
}
