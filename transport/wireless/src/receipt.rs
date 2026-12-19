// SPDX-License-Identifier: GPL-2.0-only
//! 仅对本次获得用户批准的版本持有临时映像回执。崩溃或断线后留给同一用户恢复。
use crate::{Fault, Result, binding::Scope, bundle, vault};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE},
        System::Threading::CreateMutexW,
    },
    core::w,
};
use zeroize::Zeroizing;

const LEGACY: &[u8; 8] = b"NCLAN01\0";
const MAGIC: &[u8; 8] = b"NCLAN02\0";
const PERSONAL: &[u8; 8] = b"NCLAN03\0";
const PENDING: &str = "wireless-ddi.pending";
const BAD: Fault = Fault::RecoveryPending;
const FOUR_HOURS: u64 = 14_400;

pub struct Exclusive(HANDLE);
impl Exclusive {
    pub fn take() -> Result<Self> {
        // SAFETY: 非所有者模式。只借用名称，不等待另一个进程的锁。
        let raw =
            unsafe { CreateMutexW(std::ptr::null(), 0, w!("Local\\NekoClip.Wireless.Image.1")) };
        if raw.is_null() {
            return Err(Fault::InUse);
        }
        let result = Self(raw);
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            return Err(Fault::InUse);
        }
        Ok(result)
    }
}
impl Drop for Exclusive {
    fn drop(&mut self) {
        // SAFETY: 只关闭本实例通过 CreateMutexW 取得的非空句柄。
        unsafe {
            CloseHandle(self.0);
        }
    }
}

fn path() -> Result<PathBuf> {
    Ok(vault::path().map_err(|_| BAD)?.with_file_name(PENDING))
}
fn now() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| BAD)?
        .as_secs())
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Receipt {
    pub interface: u32,
    pub binding: [u8; 32],
    started: u64,
    peer: Option<[u8; 32]>,
    // 只持久化本次已签名 Personalized 映像的票据摘要，旧版 Cryptex 回执字节不变。
    pub personal: Option<[u8; 32]>,
}
impl Receipt {
    fn encode(&self) -> Zeroizing<Vec<u8>> {
        let mut result = Zeroizing::new(Vec::with_capacity(84 + bundle::VERSION.len()));
        result.extend_from_slice(if self.personal.is_some() {
            PERSONAL
        } else if self.peer.is_some() {
            MAGIC
        } else {
            LEGACY
        });
        result.extend_from_slice(&self.interface.to_le_bytes());
        result.extend_from_slice(&self.started.to_le_bytes());
        result.extend_from_slice(&self.binding);
        if let Some(peer) = self.peer {
            result.extend_from_slice(&peer);
        }
        if let Some(signature) = self.personal {
            result.extend_from_slice(&signature);
            result.extend_from_slice(bundle::catalog::BUILD.as_bytes());
        } else {
            result.extend_from_slice(bundle::VERSION.as_bytes());
        }
        result
    }
    fn decode(blob: &[u8], clock: u64) -> Result<Self> {
        let (end, peer) = match blob.get(..8) {
            Some(header) if header == LEGACY => (52, None),
            Some(header) if header == MAGIC || header == PERSONAL => (
                84,
                Some(blob.get(52..84).ok_or(BAD)?.try_into().map_err(|_| BAD)?),
            ),
            _ => return Err(BAD),
        };
        let personal = if blob.starts_with(PERSONAL) {
            if blob.get(end + 32..) != Some(bundle::catalog::BUILD.as_bytes()) {
                return Err(BAD);
            }
            let digest = blob
                .get(end..end + 32)
                .ok_or(BAD)?
                .try_into()
                .map_err(|_| BAD)?;
            if digest == [0u8; 32] {
                return Err(BAD);
            }
            Some(digest)
        } else {
            if blob.get(end..) != Some(bundle::VERSION.as_bytes()) {
                return Err(BAD);
            }
            None
        };
        let row = Self {
            peer,
            personal,
            interface: u32::from_le_bytes(blob[8..12].try_into().map_err(|_| BAD)?),
            started: u64::from_le_bytes(blob[12..20].try_into().map_err(|_| BAD)?),
            binding: blob[20..52].try_into().map_err(|_| BAD)?,
        };
        if row.interface == 0
            || row.binding == [0; 32]
            || row.peer == Some([0; 32])
            || row.started == 0
            || row.started > clock
        {
            return Err(BAD);
        }
        Ok(row)
    }
    // 过期回执仍可以核实手机已经自行清理，但绝不能继续授权卸载。
    fn rights(&self, digest: [u8; 32], peer: [u8; 32], clock: u64) -> Result<bool> {
        let elapsed = clock.checked_sub(self.started).ok_or(BAD)?;
        if self.peer.is_some_and(|p| p != peer) {
            return Err(BAD);
        }
        if self.binding == digest {
            return Ok(elapsed <= FOUR_HOURS);
        }
        if self.peer == Some(peer) {
            return Ok(false);
        }
        Err(BAD)
    }
    pub fn owned_by(&self, live: Option<Receipt>, digest: [u8; 32]) -> bool {
        self.peer.is_some() && live == Some(*self) && self.binding == digest
    }
    pub fn may_remove(&self, scope: Scope) -> Result<bool> {
        if self.interface != scope.lan.index {
            return Err(BAD);
        }
        self.rights(scope.digest, scope.recovery_peer, now()?)
    }
    pub fn vacant() -> Result<()> {
        match path()?.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            _ => Err(BAD),
        }
    }
    #[allow(dead_code)]
    pub fn reserve(scope: Scope) -> Result<Self> {
        Self::reserve_image(scope, None)
    }
    pub fn reserve_image(scope: Scope, personal: Option<[u8; 32]>) -> Result<Self> {
        if personal == Some([0; 32]) {
            return Err(BAD);
        }
        let value = Self {
            personal,
            interface: scope.lan.index,
            binding: scope.digest,
            peer: Some(scope.recovery_peer),
            started: now()?,
        };
        let cipher = vault::dpapi(&value.encode(), true).map_err(|_| BAD)?;
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(path()?)
            .map_err(|_| BAD)?;
        file.write_all(&cipher)
            .and_then(|_| file.sync_all())
            .map_err(|_| BAD)?;
        drop(file);
        value.validate()?;
        Ok(value)
    }
    pub fn read() -> Result<Self> {
        let path = path()?;
        let attr = path.symlink_metadata().map_err(|_| BAD)?;
        if !attr.is_file() || !(1..=4096).contains(&attr.len()) {
            return Err(BAD);
        }
        let mut data = Zeroizing::new(Vec::with_capacity(attr.len() as usize));
        File::open(&path)
            .and_then(|f| f.take(4097).read_to_end(&mut data))
            .map_err(|_| BAD)?;
        if data.len() as u64 != attr.len() {
            return Err(BAD);
        }
        Self::decode(&vault::dpapi(&data, false).map_err(|_| BAD)?, now()?)
    }
    pub fn validate(&self) -> Result<()> {
        if Self::read()? != *self {
            return Err(BAD);
        }
        Ok(())
    }
    pub fn clear(self) -> Result<()> {
        self.validate()?;
        std::fs::remove_file(path()?).map_err(|_| BAD)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_accept_complete_current_scoped_image_receipts() {
        let receipt = Receipt {
            interface: 14,
            personal: None,
            binding: [8; 32],
            peer: Some([9; 32]),
            started: 100,
        };
        let personal = Receipt {
            personal: Some([42; 32]),
            ..receipt
        };
        let mut packed = personal.encode();
        assert!(packed.starts_with(PERSONAL));
        assert!(Receipt::decode(&packed, 110) == Ok(personal));
        assert!(!personal.owned_by(Some(receipt), personal.binding));
        for n in 0..packed.len() {
            assert!(Receipt::decode(&packed[..n], 110).is_err())
        }
        packed[84..116].fill(0);
        assert!(Receipt::decode(&packed, 110).is_err());
        let mut raw = receipt.encode();
        let sealed = vault::dpapi(&raw, true).unwrap();
        let clear = vault::dpapi(&sealed, false).unwrap();
        assert!(Receipt::decode(&clear, 110) == Ok(receipt));
        for len in 0..raw.len() {
            assert!(Receipt::decode(&raw[..len], 110).is_err());
        }
        assert!(Receipt::decode(&raw, 99).is_err());
        let stale = Receipt::decode(&raw, 101 + FOUR_HOURS).unwrap();
        assert_eq!(stale.rights([8; 32], [9; 32], 101 + FOUR_HOURS), Ok(false));
        assert!(stale.owned_by(Some(receipt), [8; 32]));
        assert!(!stale.owned_by(None, [8; 32]));
        assert!(!stale.owned_by(Some(receipt), [7; 32]));
        assert!(!stale.owned_by(
            Some(Receipt {
                started: 99,
                ..receipt
            }),
            [8; 32]
        ));
        raw[20..52].fill(0);
        assert!(Receipt::decode(&raw, 110).is_err());
        raw[20] = 5;
        raw[84] ^= 1;
        assert!(Receipt::decode(&raw, 110).is_err());
    }
    #[test]
    fn scope_and_time_never_expand_removal_rights() {
        let current = Receipt {
            interface: 3,
            personal: None,
            started: 500,
            binding: [7; 32],
            peer: Some([6; 32]),
        };
        assert_eq!(current.rights([7; 32], [6; 32], 501), Ok(true));
        assert_eq!(current.rights([7; 32], [6; 32], 500 + FOUR_HOURS), Ok(true));
        assert_eq!(
            current.rights([7; 32], [6; 32], 501 + FOUR_HOURS),
            Ok(false)
        );
        assert_eq!(current.rights([4; 32], [6; 32], 501), Ok(false));
        assert!(current.rights([7; 32], [1; 32], 501).is_err());
        assert!(current.rights([4; 32], [1; 32], 501).is_err());
        assert!(current.rights([7; 32], [6; 32], 499).is_err());
        let previous = Receipt {
            peer: None,
            ..current
        };
        assert!(Receipt::decode(&previous.encode(), 501) == Ok(previous));
        assert_eq!(previous.rights([7; 32], [6; 32], 501), Ok(true));
        assert!(previous.rights([4; 32], [6; 32], 501).is_err());
    }
    #[test]
    fn handles_are_exclusive_and_release_on_drop() {
        let first = Exclusive::take().unwrap();
        assert!(matches!(Exclusive::take(), Err(Fault::InUse)));
        drop(first);
        assert!(Exclusive::take().is_ok());
    }
}
