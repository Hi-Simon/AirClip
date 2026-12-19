// SPDX-License-Identifier: GPL-2.0-only
//! 本地绑定包含配对公钥、手机标记、Windows 网络标记和选定接口。不会记录 SSID 或地址。
use crate::{Fault, Result, lan::Lan, vault::Record};
use sha2::{Digest, Sha256};
use windows_sys::Win32::NetworkManagement::IpHelper::*;

fn network(index: u32) -> Result<[u8; 16]> {
    use windows_sys::Win32::Foundation::ERROR_BUFFER_OVERFLOW;
    let flags = GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_MULTICAST
        | GAA_FLAG_SKIP_DNS_SERVER
        | GAA_FLAG_SKIP_FRIENDLY_NAME;
    let mut len = 16 * 1024u32;
    for _ in 0..3 {
        if !(1..=1024 * 1024).contains(&len) {
            break;
        }
        let mut storage = vec![0u64; (len as usize).div_ceil(8)];
        let mut next = storage.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        // SAFETY: Windows 分配链表到本次对齐的可写缓冲区。存储在遍历期间存活。
        let status = unsafe { GetAdaptersAddresses(0, flags, std::ptr::null(), next, &mut len) };
        if status == ERROR_BUFFER_OVERFLOW {
            continue;
        }
        if status != 0 {
            break;
        }
        while !next.is_null() {
            // SAFETY: 成功时 Next 为同一 Windows 返回链表内的结构或空指针。
            let entry = unsafe { &*next };
            let head = unsafe { entry.Anonymous1.Anonymous };
            if head.IfIndex == index && index != 0 {
                if (head.Length as usize)
                    < std::mem::offset_of!(IP_ADAPTER_ADDRESSES_LH, NetworkGuid) + 16
                {
                    break;
                }
                let id = entry.NetworkGuid;
                let mut bytes = [0u8; 16];
                bytes[..4].copy_from_slice(&id.data1.to_le_bytes());
                bytes[4..6].copy_from_slice(&id.data2.to_le_bytes());
                bytes[6..8].copy_from_slice(&id.data3.to_le_bytes());
                bytes[8..].copy_from_slice(&id.data4);
                return if bytes == [0; 16] {
                    Err(Fault::WirelessBinding)
                } else {
                    Ok(bytes)
                };
            }
            next = entry.Next;
        }
        break;
    }
    Err(Fault::WirelessBinding)
}
fn token(index: u32, ip: [u8; 4], guid: [u8; 16], phone: [u8; 32], key: [u8; 32]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"NekoClip/DirectLAN/1\0");
    h.update(index.to_le_bytes());
    h.update(ip);
    h.update(guid);
    h.update(phone);
    h.update(key);
    h.finalize().into()
}
// 配对标识只用于独立版跨已获准网络复核同一部手机。它不能用来连接网络或证明对端身份。
fn paired_owner(phone: [u8; 32], public: [u8; 32]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"NekoClip/Desktop/ImageOwner/1\0");
    h.update(phone);
    h.update(public);
    h.finalize().into()
}
#[derive(Clone, Copy)]
pub struct Scope {
    pub lan: Lan,
    guid: [u8; 16],
    pub digest: [u8; 32],
    // 仅用于同一网络重新分配地址后的只读恢复核查，不能授权挂载或剪贴板访问。
    pub recovery_peer: [u8; 32],
    #[allow(dead_code)]
    pub(crate) image_owner: [u8; 32],
}
impl Scope {
    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn fixture(index: u8, owner: u8) -> Self {
        Self {
            lan: Lan {
                ip: std::net::Ipv4Addr::new(192, 0, 2, index),
                v6: None,
                prefix: 24,
                index: index.into(),
            },
            guid: [index; 16],
            digest: [index; 32],
            recovery_peer: [index; 32],
            image_owner: [owner; 32],
        }
    }
    pub fn local(index: u32, expected: Option<[u8; 32]>) -> Result<Self> {
        let lan = Lan::choose(index).map_err(|_| Fault::WirelessBinding)?;
        let guid = network(index)?;
        let record = Record::load().map_err(|_| Fault::Trust)?;
        let digest = token(
            index,
            lan.ip.octets(),
            guid,
            record.phone,
            record.key.e_public_key.to_bytes(),
        );
        if expected.is_some_and(|h| h != digest) {
            return Err(Fault::WirelessBinding);
        }
        let recovery_peer = token(
            index,
            [0; 4],
            guid,
            record.phone,
            record.key.e_public_key.to_bytes(),
        );
        Ok(Self {
            lan,
            guid,
            digest,
            recovery_peer,
            image_owner: paired_owner(record.phone, record.key.e_public_key.to_bytes()),
        })
    }
    pub fn current(&self) -> Result<()> {
        self.lan.still_valid().map_err(|_| Fault::WirelessBinding)?;
        if network(self.lan.index)? != self.guid {
            return Err(Fault::WirelessBinding);
        }
        Ok(())
    }
    pub fn record(&self) -> Result<Record> {
        self.current()?;
        let record = Record::load().map_err(|_| Fault::Trust)?;
        if token(
            self.lan.index,
            self.lan.ip.octets(),
            self.guid,
            record.phone,
            record.key.e_public_key.to_bytes(),
        ) != self.digest
        {
            return Err(Fault::WrongPhone);
        }
        Ok(record)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_roaming_receipt_binds_both_halves_of_the_pair() {
        let owner = paired_owner([1; 32], [2; 32]);
        assert_ne!(owner, paired_owner([2; 32], [2; 32]));
        assert_ne!(owner, paired_owner([1; 32], [1; 32]));
        assert_ne!(owner, token(0, [0; 4], [0; 16], [1; 32], [2; 32]));
    }
    #[test]
    fn binding_is_scoped_to_the_pair_and_current_lan() {
        let one = token(5, [1; 4], [2; 16], [3; 32], [4; 32]);
        for other in [
            token(6, [1; 4], [2; 16], [3; 32], [4; 32]),
            token(5, [2; 4], [2; 16], [3; 32], [4; 32]),
            token(5, [1; 4], [3; 16], [3; 32], [4; 32]),
            token(5, [1; 4], [2; 16], [4; 32], [4; 32]),
            token(5, [1; 4], [2; 16], [3; 32], [5; 32]),
        ] {
            assert!(one != other);
        }
    }
    #[test]
    fn optional_local_interface_only() {
        if let Ok(value) = std::env::var("NC_VERIFY_INTERFACE") {
            let index = value.parse().unwrap();
            let addr = network(index).expect("未取得 Windows 网络标记");
            assert!(addr != [0; 16] && network(index) == Ok(addr));
        }
    }
}
