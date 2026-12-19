// SPDX-License-Identifier: GPL-2.0-only
//! OLE 只能在有消息循环的 STA 上运行。普通文字和图片不创建该线程。
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
};
use windows_sys::Win32::{
    Foundation::{HANDLE, WAIT_OBJECT_0},
    System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects},
};
unsafe extern "C" {
    fn nc_files_run(stop: HANDLE, ready: HANDLE) -> i32;
}
struct Service {
    stop: Arc<OwnedHandle>,
    thread: Option<JoinHandle<i32>>,
}
impl Drop for Service {
    fn drop(&mut self) {
        // SAFETY: 事件由 Arc 持有，直到 OLE 线程清理其剪贴板登记并结束。
        unsafe { SetEvent(self.stop.as_raw_handle()) };
        if let Some(worker) = self.thread.take() {
            let _ = worker.join();
        }
    }
}
fn event() -> Option<Arc<OwnedHandle>> {
    // SAFETY: 未命名手动重置事件，不可继承，非空时恰有一个所有者。
    unsafe {
        let handle = CreateEventW(std::ptr::null(), 1, 0, std::ptr::null());
        (!handle.is_null()).then(|| Arc::new(OwnedHandle::from_raw_handle(handle)))
    }
}
impl Service {
    fn spawn() -> Option<Self> {
        let stop = event()?;
        let ready = event()?;
        let (cancel, started) = (stop.clone(), ready.clone());
        let worker = thread::Builder::new()
            .name("files-ole".into())
            .spawn(move || {
                // SAFETY: 两个事件的所有者在调用返回前均有效，C++ 不持有返回后的借用。
                unsafe { nc_files_run(cancel.as_raw_handle(), started.as_raw_handle()) }
            })
            .ok()?;
        let wait = [ready.as_raw_handle(), worker.as_raw_handle()];
        let server = Self {
            stop,
            thread: Some(worker),
        };
        // SAFETY: 两个句柄都由当前栈帧间接持有。启动超时同样走 Drop。
        let rc = unsafe { WaitForMultipleObjects(2, wait.as_ptr(), 0, 2000) };
        (rc == WAIT_OBJECT_0).then_some(server)
    }
    fn alive(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }
}
static SERVER: Mutex<Option<Service>> = Mutex::new(None);
pub(super) fn start() -> bool {
    let Ok(mut s) = SERVER.lock() else {
        return false;
    };
    if s.as_ref().is_none_or(|server| !server.alive()) {
        drop(s.take());
        *s = Service::spawn();
    }
    s.is_some()
}
pub(super) fn stop() {
    if let Ok(mut s) = SERVER.lock() {
        drop(s.take())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "需要普通 Windows 交互会话。只进行心跳通信，不发文件、不登记系统剪贴板"]
    fn embedded_lifecycle() {
        let rt = crate::abi::runtime().unwrap();
        let started = std::time::Instant::now();
        for _ in 0..50 {
            assert!(start());
            assert!(start()); // 不重复创建
            rt.block_on(async {
                assert!(!crate::file_link::probe(false).await); // 拒绝把同进程冒充外部插件
                assert!(crate::file_link::probe(true).await);
                assert!(crate::file_link::probe(true).await);
            });
            stop();
            assert!(!rt.block_on(crate::file_link::probe(true)));
        }
        std::println!(
            "50 次按需启停，100 次本机通道确认，耗时 {} 毫秒",
            started.elapsed().as_millis()
        );
    }
}
