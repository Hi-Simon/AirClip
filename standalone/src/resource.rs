// SPDX-License-Identifier: GPL-2.0-only
//! 只保留数据结构可以表达的边界。每次真正需要连续缓冲时才向系统查询余量。
use crate::pixels::Bytes;
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

// RemoteXPC 的 Dictionary 内容长度为 u32，4 字节对齐。{command: DATA, data: ...}
// 固定部分为 count(4) + command(8 + 8 + 8) + data(8 + 8)，不含 XPC 外层。
pub const DATA: usize = (u32::MAX as usize & !3) - 44;
pub fn available(n: usize) -> bool {
    if n < 1 << 20 {
        return true;
    }
    let mut m = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: dwLength 与此版本的结构完全匹配，指针在调用期间有效。
    unsafe {
        GlobalMemoryStatusEx(&mut m) != 0
            && n as u64
                <= m.ullAvailPhys
                    .min(m.ullAvailPageFile)
                    .min(m.ullAvailVirtual)
    }
}
pub fn allocate(n: usize) -> Option<Bytes> {
    if !available(n) {
        return None;
    }
    let mut data = Bytes::new(Vec::new());
    data.try_reserve_exact(n).ok()?;
    data.resize(n, 0);
    Some(data)
}
