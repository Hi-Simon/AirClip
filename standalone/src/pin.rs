// SPDX-License-Identifier: GPL-2.0-only
//! 只在本机窗口的子控件显示配对码。支持鼠标取消、Esc、最小化和标题栏关闭。
use crate::Check;
use std::{
    ptr::{null, null_mut},
    sync::OnceLock,
};
use windows_sys::{
    Win32::{
        Foundation::HWND,
        Graphics::Gdi::{COLOR_BTNFACE, DEFAULT_GUI_FONT, GetStockObject},
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    },
    core::w,
};
use zeroize::Zeroizing;

const CLASS: *const u16 = w!("NekoClip.Plugin.Pairing.1");
static REGISTERED: OnceLock<bool> = OnceLock::new();

unsafe extern "system" fn dispatch(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> isize {
    // SAFETY: 此回调仅在用户界面线程收到系统分派时对本窗口进行操作。
    unsafe {
        if msg == WM_CLOSE || (msg == WM_COMMAND && wparam == IDCANCEL as usize && lparam != 0) {
            DestroyWindow(hwnd);
            return 0;
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}
fn wide(s: &str) -> Zeroizing<Vec<u16>> {
    Zeroizing::new(s.encode_utf16().chain([0]).collect())
}

pub struct Dialog(HWND);
impl Dialog {
    pub fn check() -> Check<()> {
        let _temporary = Self::create("123456", false)?;
        Ok(())
    }
    pub fn show(pin: &str) -> Check<Self> {
        Self::create(pin, true)
    }
    fn create(pin: &str, visible: bool) -> Check<Self> {
        if pin.len() != 6 || !pin.bytes().all(|c| c.is_ascii_digit()) || pin == "000000" {
            return Err("配对码格式无效，已停止");
        }
        let content = wide(pin);
        // SAFETY: 类名和回调在整个进程中有效。子控件均由当前线程创建和销毁。
        unsafe {
            let app = GetModuleHandleW(null());
            if app.is_null()
                || !*REGISTERED.get_or_init(|| {
                    let class = WNDCLASSW {
                        hInstance: app,
                        lpfnWndProc: Some(dispatch),
                        lpszClassName: CLASS,
                        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                        hbrBackground: (COLOR_BTNFACE as usize + 1) as _,
                        ..Default::default()
                    };
                    RegisterClassW(&class) != 0
                })
            {
                return Err("配对窗口注册失败");
            }
            let x = (GetSystemMetrics(SM_CXSCREEN) - 428).max(0) / 2;
            let y = (GetSystemMetrics(SM_CYSCREEN) - 240).max(0) / 2;
            let hwnd = CreateWindowExW(
                WS_EX_APPWINDOW,
                CLASS,
                w!("NekoClip  ·  配对 iPhone"),
                WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN,
                x,
                y,
                428,
                240,
                null_mut(),
                null_mut(),
                app,
                null(),
            );
            if hwnd.is_null() {
                return Err("创建本地配对窗口失败");
            }
            let dialog = Self(hwnd);
            if SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) == 0 {
                return Err("无法启用本地配对码窗口保护，已停止");
            }
            let label = |text: *const u16, top: i32, height: i32| {
                CreateWindowExW(
                    0,
                    w!("STATIC"),
                    text,
                    WS_CHILD | WS_VISIBLE | 1,
                    4,
                    top,
                    400,
                    height,
                    hwnd,
                    null_mut(),
                    app,
                    null(),
                )
            };
            let prompt = label(w!("请在你的 iPhone 上输入下方配对码"), 16, 25);
            let number = label(content.as_ptr(), 50, 32);
            let tip = label(
                w!(
                    "在手机上完成后自动关闭。请勿分享配对码。\r\n可最小化窗口，关闭窗口将取消配对。"
                ),
                89,
                46,
            );
            let cancel = CreateWindowExW(
                0,
                w!("BUTTON"),
                w!("取消配对  (Esc)"),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP,
                127,
                147,
                154,
                34,
                hwnd,
                IDCANCEL as usize as _,
                app,
                null(),
            );
            if [prompt, number, tip, cancel].iter().any(|v| v.is_null()) {
                return Err("无法显示配对控件");
            }
            for control in [prompt, tip, cancel] {
                SendMessageW(
                    control,
                    WM_SETFONT,
                    GetStockObject(DEFAULT_GUI_FONT) as usize,
                    1,
                );
            }
            if visible {
                ShowWindow(hwnd, SW_SHOW);
                SetForegroundWindow(hwnd);
            }
            Ok(dialog)
        }
    }
    pub fn pump(&self) -> Check<()> {
        // SAFETY: 处理本用户界面线程的消息，包含按钮收到的键盘事件。
        unsafe {
            let mut msg = MSG::default();
            for _ in 0..64 {
                if IsWindow(self.0) == 0 || PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) == 0
                {
                    break;
                }
                if msg.message == WM_QUIT || (msg.message == WM_KEYDOWN && msg.wParam == 0x1b) {
                    SendMessageW(self.0, WM_CLOSE, 0, 0);
                    break;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if IsWindow(self.0) == 0 {
                return Err("已取消无线配对，未写入新记录");
            }
        }
        Ok(())
    }
}
impl Drop for Dialog {
    fn drop(&mut self) {
        // SAFETY: 本窗口在同一线程创建并释放。即使网络超时，子控件也一并销毁。
        unsafe {
            if IsWindow(self.0) != 0 {
                DestroyWindow(self.0);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_invalid_codes_without_ui() {
        for value in ["000000", "00000", "１２３４５６", "12345\n", "1234567"] {
            assert!(Dialog::show(value).is_err())
        }
    }
    #[test]
    fn exit_by_button_escape_title_or_drop() {
        // 不显示，不向手机发起连接，仅向本测试线程自己的隐藏窗口投递合成消息。
        unsafe {
            for mode in 0..4 {
                let d = Dialog::create("314159", false).unwrap();
                let hwnd = d.0;
                let button = GetDlgItem(hwnd, IDCANCEL);
                assert!(!button.is_null());
                assert!(d.pump().is_ok());
                match mode {
                    0 => {
                        SendMessageW(button, BM_CLICK, 0, 0);
                    }
                    1 => {
                        assert_ne!(PostMessageW(button, WM_KEYDOWN, 0x1b, 0), 0);
                    }
                    2 => {
                        assert_ne!(PostMessageW(hwnd, WM_SYSCOMMAND, SC_CLOSE as usize, 0), 0);
                    }
                    _ => {}
                }
                if mode < 3 {
                    assert!(d.pump().is_err(), "关闭测试路径 {mode}")
                }
                drop(d);
                assert_eq!(IsWindow(hwnd), 0);
                assert_eq!(IsWindow(button), 0);
            }
        }
    }
}
