// SPDX-License-Identifier: GPL-2.0-only
//! 仅对本次获得用户批准的版本持有临时映像回执。崩溃或断线后留给同一用户恢复。
use crate::{Fault, Result, binding::Scope, bundle, vault};
use std::{
    fs::OpenOptions,
    io::{Read, Write},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE},
    Storage::FileSystem::{
        FILE_FLAG_OPEN_REPARSE_POINT, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        MoveFileExW,
    },
    System::Threading::CreateMutexW,
};
use zeroize::Zeroizing;

const LEGACY: &[u8; 8] = b"NCLAN01\0";
const MAGIC: &[u8; 8] = b"NCLAN02\0";
const PERSONAL: &[u8; 8] = b"NCLAN03\0";
const DESKTOP: &[u8; 8] = b"NCLAN04\0";
const PENDING: &str = "wireless-ddi.pending";
const BAD: Fault = Fault::RecoveryPending;
const FOUR_HOURS: u64 = 14_400;

pub struct Exclusive(HANDLE);
impl Exclusive {
    pub fn take() -> Result<Self> {
        Self::named("Local\\NekoClip.Wireless.Image.1")
    }
    fn named(name: &str) -> Result<Self> {
        let wide = name.encode_utf16().chain([0]).collect::<Vec<_>>();
        // SAFETY: 非所有者模式。只借用零结尾名称，不等待另一个进程的锁。
        let raw = unsafe { CreateMutexW(std::ptr::null(), 0, wide.as_ptr()) };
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
struct Approval {
    owner: [u8; 32],
    confirmed: bool,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Receipt {
    pub interface: u32,
    pub binding: [u8; 32],
    started: u64,
    peer: Option<[u8; 32]>,
    // 只持久化本次已签名 Personalized 映像的票据摘要，旧版 Cryptex 回执字节不变。
    pub personal: Option<[u8; 32]>,
    desktop: Option<Approval>,
}
impl Receipt {
    fn encode(&self) -> Zeroizing<Vec<u8>> {
        let mut result = Zeroizing::new(Vec::with_capacity(84 + bundle::VERSION.len()));
        if let Some(proof) = self.desktop {
            result.extend_from_slice(DESKTOP);
            result.extend_from_slice(&proof.owner);
            result.push(u8::from(proof.confirmed));
        }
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
        let (desktop, blob) = if blob.starts_with(DESKTOP) {
            let owner = blob.get(8..40).ok_or(BAD)?.try_into().map_err(|_| BAD)?;
            let confirmed = *blob.get(40).ok_or(BAD)?;
            if confirmed > 1 || owner == [0u8; 32] {
                return Err(BAD);
            }
            (
                Some(Approval {
                    owner,
                    confirmed: confirmed == 1,
                }),
                &blob[41..],
            )
        } else {
            (None, blob)
        };
        let (end, peer) = match blob.get(..8) {
            Some(header) if header == LEGACY && desktop.is_none() => (52, None),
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
            desktop,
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
    // 只有独立版信任门已验证本次接口后才可调用。跨网恢复仍须另行通过手机身份和已安装映像检查。
    fn trusted_rights(&self, owner: [u8; 32], live: Option<Self>, clock: u64) -> Result<bool> {
        let proof = self.desktop.ok_or(BAD)?;
        let elapsed = clock.checked_sub(self.started).ok_or(BAD)?;
        if proof.owner != owner || owner == [0; 32] || live.is_some_and(|v| v != *self) {
            return Err(BAD);
        }
        Ok(proof.confirmed && (live.is_some() || elapsed <= FOUR_HOURS))
    }
    pub(crate) fn release_rights(
        &self,
        scope: Scope,
        live: Option<Self>,
        desktop: bool,
    ) -> Result<bool> {
        if live.is_some_and(|v| v != *self) {
            return Err(BAD);
        }
        if self.desktop.is_some() {
            if !desktop {
                return Err(BAD);
            }
            // 预留回执不授予卸载权，即使仍是原网络。可凭两次空结果清掉本地记录。
            return self.trusted_rights(scope.image_owner, live, now()?);
        }
        Ok(self.may_remove(scope)? || self.owned_by(live, scope.digest))
    }
    #[allow(dead_code)]
    pub(crate) fn reusable(&self, scope: Scope, desktop: bool) -> bool {
        if self.desktop.is_some() {
            desktop
                && self.desktop.is_some_and(|p| {
                    p.confirmed && p.owner == scope.image_owner && p.owner != [0; 32]
                })
        } else {
            self.owned_by(Some(*self), scope.digest)
        }
    }
    /// 桌面程序只认由同一配对创建的回执。预留回执只能用于核实加载结果。
    #[allow(dead_code)]
    pub(crate) fn desktop_owner(&self, scope: Scope) -> bool {
        self.desktop
            .is_some_and(|p| p.owner != [0; 32] && p.owner == scope.image_owner)
    }

    /// 升级助手运行时尚未初始化设备会话。这里只确认记录完整且已提交，不授予设备操作权限。
    #[allow(dead_code)]
    pub(crate) fn retained(plain: &[u8]) -> bool {
        now()
            .and_then(|clock| Self::decode(plain, clock))
            .is_ok_and(|r| r.desktop.is_some_and(|p| p.confirmed && p.owner != [0; 32]))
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
        Self::reserve_for(scope, personal, false)
    }
    pub(crate) fn reserve_for(
        scope: Scope,
        personal: Option<[u8; 32]>,
        desktop: bool,
    ) -> Result<Self> {
        if personal == Some([0; 32]) || (desktop && scope.image_owner == [0; 32]) {
            return Err(BAD);
        }
        let value = Self {
            desktop: desktop.then_some(Approval {
                owner: scope.image_owner,
                confirmed: false,
            }),
            personal,
            interface: scope.lan.index,
            binding: scope.digest,
            peer: Some(scope.recovery_peer),
            started: now()?,
        };
        value.persist(None)?;
        Ok(value)
    }
    #[allow(dead_code)]
    pub(crate) fn confirm(self) -> Result<Self> {
        let Some(approval) = self.desktop else {
            return Ok(self);
        };
        if approval.confirmed {
            return Err(BAD);
        }
        let confirmed = Self {
            desktop: Some(Approval {
                confirmed: true,
                ..approval
            }),
            ..self
        };
        confirmed.persist(Some(self))?;
        Ok(confirmed)
    }
    fn persist(&self, before: Option<Self>) -> Result<()> {
        // 写入完成后在同目录提交。第一次提交绝不覆盖现存回执，升级必须仍是原预留记录。
        let cipher = vault::dpapi(&self.encode(), true).map_err(|_| BAD)?;
        let dest = path()?;
        let tmp = dest.with_file_name(format!(
            "wireless-ddi-{}-{}.tmp",
            std::process::id(),
            self.started
        ));
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp)
            .map_err(|_| BAD)?;
        let written = file.write_all(&cipher).and_then(|_| file.sync_all());
        drop(file);
        let step = (|| {
            written.map_err(|_| BAD)?;
            let mut flags = MOVEFILE_WRITE_THROUGH;
            if let Some(prev) = before {
                prev.validate()?;
                flags |= MOVEFILE_REPLACE_EXISTING;
            }
            let wide =
                |p: &std::path::Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
            // SAFETY: 两个 NUL 结尾的路径在同一次同步调用中有效。
            if unsafe { MoveFileExW(wide(&tmp).as_ptr(), wide(&dest).as_ptr(), flags) } == 0 {
                return Err(BAD);
            }
            self.validate()
        })();
        if step.is_err() {
            let _ = std::fs::remove_file(tmp);
        }
        step
    }
    pub fn read() -> Result<Self> {
        let path = path()?;
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .map_err(|_| BAD)?;
        let attr = file.metadata().map_err(|_| BAD)?;
        if !attr.is_file() || !(1..=4096).contains(&attr.len()) {
            return Err(BAD);
        }
        let mut data = Zeroizing::new(Vec::with_capacity(attr.len() as usize));
        file.take(4097).read_to_end(&mut data).map_err(|_| BAD)?;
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
            desktop: None,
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
            desktop: None,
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
    fn roaming_requires_confirmed_same_pair_and_unchanged_record() {
        let owner = [2; 32];
        let mut r = Receipt {
            desktop: Some(Approval {
                owner,
                confirmed: false,
            }),
            binding: [1; 32],
            peer: Some([3; 32]),
            interface: 1,
            personal: None,
            started: 100,
        };
        for personal in [None, Some([7; 32])] {
            r.personal = personal;
            for confirmed in [false, true] {
                r.desktop = Some(Approval { owner, confirmed });
                let bytes = r.encode();
                assert!(Receipt::decode(&bytes, 101) == Ok(r));
                for k in 0..bytes.len() {
                    assert!(Receipt::decode(&bytes[..k], 101).is_err());
                }
                let mut bad = bytes.clone();
                bad[40] = 2;
                assert!(Receipt::decode(&bad, 101).is_err());
                bad[40] = 1;
                bad[8..40].fill(0);
                assert!(Receipt::decode(&bad, 101).is_err());
                assert_eq!(r.trusted_rights(owner, None, 101), Ok(confirmed));
                assert!(r.trusted_rights([4; 32], Some(r), 101).is_err());
                assert!(
                    r.trusted_rights(owner, Some(Receipt { started: 99, ..r }), 101)
                        .is_err()
                );
                assert_eq!(r.trusted_rights(owner, None, 101 + FOUR_HOURS), Ok(false));
                assert_eq!(
                    r.trusted_rights(owner, Some(r), 101 + FOUR_HOURS),
                    Ok(confirmed)
                );
            }
        }
    }
    #[test]
    fn handles_are_exclusive_and_release_on_drop() {
        // 不抢占日常实例的生产互斥体，仍通过完全相同的 Windows 句柄路径检验独占。
        let name = format!("Local\\AirClip.Test.Image.{}", std::process::id());
        let first = Exclusive::named(&name).unwrap();
        assert!(matches!(Exclusive::named(&name), Err(Fault::InUse)));
        drop(first);
        assert!(Exclusive::named(&name).is_ok());
    }
}
