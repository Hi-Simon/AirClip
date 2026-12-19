// SPDX-License-Identifier: GPL-2.0-only
use crate::session::Signals;
use std::panic::{AssertUnwindSafe, catch_unwind};

// 与 DeviceBridge.cs 和 device.ps1 共用数值，只跨界传递固定错误码。
#[allow(dead_code)] // 同一组固定错误码在两个独立通信库之间共用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub(crate) enum Fault {
    Internal = 1,
    AppleService = 2,
    Offline = 3,
    Ambiguous = 4,
    Trust = 5,
    WrongPhone = 6,
    Locked = 7,
    LockUnknown = 8,
    Tunnel = 9,
    ClipboardMissing = 10,
    Disconnected = 11,
    Expired = 12,
    Denied = 13,
    Incompatible = 14,
    ClipboardOpen = 15,
    WirelessBinding = 17,
    RecoveryPending = 18,
    ImageFailed = 19,
    SessionSpent = 20,
    InUse = 21,
    ExistingImage = 22,
    NeedsAssets = 23,
    InvalidRelease = 24,
    LegacyRelease = 25,
    UnsupportedServices = 26,
    HardwareMismatch = 27,
    AssetDownload = 28,
    AssetMismatch = 29,
    TicketRejected = 30,
}
pub(crate) type Result<T> = std::result::Result<T, Fault>;

pub(crate) fn runtime() -> Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| Fault::Internal)
}

pub(crate) fn guarded(f: impl FnOnce() -> Result<()>) -> i32 {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(())) => 0,
        Ok(Err(code)) => code as i32,
        Err(_) => Fault::Internal as i32,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn nc_device_abi() -> u32 {
    2
}

#[unsafe(no_mangle)]
pub extern "C" fn nc_create() -> *mut Signals {
    Box::into_raw(Box::new(Signals::default()))
}

/// # Safety
/// signals 为 nc_create 创建且未释放的指针。可在 UI 线程并发唤醒。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_wake(signals: *const Signals, flags: u32) {
    if let Some(state) = unsafe { signals.as_ref() } {
        state.request(flags);
    }
}

/// # Safety
/// 等 nc_run、nc_wake 全部返回后，由工作线程唯一释放。
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_free(signals: *mut Signals) {
    if !signals.is_null() {
        drop(unsafe { Box::from_raw(signals) });
    }
}
