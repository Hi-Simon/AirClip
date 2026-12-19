// SPDX-License-Identifier: GPL-2.0-only
//! 普通用户进程和 AppContainer 的 Local\ 内核对象可能在不同命名空间。
//! 两个入口在执行业务前另外独占一个回环地址。只做 bind，永不 listen / connect / 收发。
//! 系统会在最后一个句柄释放或进程异常退出时回收。占用或拒绝时禁止开始同步。
use std::{
    net::{Ipv4Addr, SocketAddr},
    os::windows::io::AsRawSocket,
};
use tokio::net::TcpSocket;
use windows_sys::Win32::Networking::WinSock::{SO_EXCLUSIVEADDRUSE, SOL_SOCKET, setsockopt};

pub(crate) fn acquire() -> Option<TcpSocket> {
    bind(51746)
}
fn bind(port: u16) -> Option<TcpSocket> {
    let gate = TcpSocket::new_v4().ok()?;
    let yes = 1i32;
    // SAFETY: 句柄由 gate 保持存活。Winsock 在此调用期间只读取一个 BOOL。
    if unsafe {
        setsockopt(
            gate.as_raw_socket() as _,
            SOL_SOCKET,
            SO_EXCLUSIVEADDRUSE,
            (&yes as *const i32).cast(),
            4,
        )
    } != 0
    {
        return None;
    }
    gate.bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
        .ok()?;
    Some(gate)
}

#[cfg(test)]
mod tests {
    #[test]
    fn release_across_modes() {
        // 使用系统分配的临时端口，已有正式版占用生产门闩时也可独立验证。
        let lock = super::bind(0).expect("本机回环地址可独占");
        let port = lock.local_addr().unwrap().port();
        assert!(super::bind(port).is_none());
        // 专用回环门闩不能挡住正常配对使用该端口的另一指定地址。只做 bind，无对外监听。
        let second = tokio::net::TcpSocket::new_v4().unwrap();
        second.bind(([127, 0, 0, 2], port).into()).unwrap();
        drop(second);
        drop(lock);
        assert!(super::bind(port).is_some());
    }
}
