// SPDX-License-Identifier: GPL-2.0-only
//! 仅向编译进程序的 HTTPS 站点索取公开资源，不向站点传送设备版本、配对、凭据或私有标识。
use super::{Artifact, ImageKind, catalog};
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{Foundation::GetLastError, Networking::WinHttp::*},
    core::w,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Failure {
    Retry,
    Blocked,
    Corrupt,
    Stopped,
    Disk,
}
pub(crate) type Response<T> = std::result::Result<T, Failure>;
#[cfg(debug_assertions)]
pub(crate) static LAST_HTTP_ERROR: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(0);
fn system_failure() -> Failure {
    // SAFETY: 在调用 WinHTTP 失败后立即从同一个线程读出错误码。
    let code = unsafe { GetLastError() };
    #[cfg(debug_assertions)]
    LAST_HTTP_ERROR.store(code, std::sync::atomic::Ordering::Relaxed);
    match code {
        ERROR_WINHTTP_TIMEOUT
        | ERROR_WINHTTP_NAME_NOT_RESOLVED
        | ERROR_WINHTTP_CANNOT_CONNECT
        | ERROR_WINHTTP_CONNECTION_ERROR
        | ERROR_WINHTTP_RESEND_REQUEST => Failure::Retry,
        _ => Failure::Blocked,
    }
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
struct Handle(*mut c_void);
impl Handle {
    fn valid(p: *mut c_void) -> Response<Self> {
        if p.is_null() {
            Err(system_failure())
        } else {
            Ok(Self(p))
        }
    }
    fn option(&self, id: u32, n: u32) -> Response<()> {
        // SAFETY: 调用使用的选项均接收一个 DWORD，WinHTTP 在同步调用期间读取。
        if unsafe { WinHttpSetOption(self.0, id, (&raw const n).cast(), 4) } == 0 {
            Err(system_failure())
        } else {
            Ok(())
        }
    }
    fn header(&self, key: u32) -> Response<Option<u32>> {
        let mut bytes = 4;
        let mut num = 0u32;
        // SAFETY: 数字头的缓冲区及长度均为 DWORD，句柄活到函数结束。
        if unsafe {
            WinHttpQueryHeaders(
                self.0,
                key | WINHTTP_QUERY_FLAG_NUMBER,
                null(),
                (&raw mut num).cast(),
                &mut bytes,
                null_mut(),
            )
        } == 0
        {
            return if unsafe { GetLastError() } == ERROR_WINHTTP_HEADER_NOT_FOUND {
                Ok(None)
            } else {
                Err(Failure::Blocked)
            };
        }
        if bytes != 4 {
            return Err(Failure::Blocked);
        }
        Ok(Some(num))
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: 一对一的同步会话、连接与请求句柄。始终先关闭请求。
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}

pub(crate) fn address(kind: ImageKind, asset: Artifact, backup: bool) -> (&'static str, String) {
    if asset.name == catalog::ROOT.name {
        if backup {
            return (
                "www.apple.com",
                "/appleca/AppleIncRootCertificate.cer".into(),
            );
        }
        return (
            "raw.githubusercontent.com",
            format!(
                "/apple-oss-distributions/security_certificates/{}/certificates/roots/{}.cer",
                catalog::CERT_REVISION,
                asset.digest
            ),
        );
    }
    if backup {
        return (
            "api.github.com",
            format!(
                "/repos/doronz88/DeveloperDiskImage/git/blobs/{}",
                asset.blob
            ),
        );
    }
    (
        "raw.githubusercontent.com",
        format!(
            "/doronz88/DeveloperDiskImage/{}/PersonalizedImages/Xcode_iOS_DDI_{}/{}",
            catalog::REVISION,
            kind.name(),
            asset.name
        ),
    )
}

fn accept(status: Option<u32>, length: Option<u32>, size: usize) -> Response<()> {
    match status {
        Some(200) if length.is_none_or(|x| x as usize == size) => Ok(()),
        Some(200) => Err(Failure::Corrupt),
        Some(403 | 404 | 408 | 429 | 500..=599) => Err(Failure::Retry),
        _ => Err(Failure::Blocked),
    }
}
pub(crate) struct Reader {
    request: Handle,
    _connection: Handle,
    _session: Handle,
}
impl Reader {
    pub(crate) fn open(kind: ImageKind, file: Artifact, backup: bool) -> Response<Self> {
        let (host, path) = address(kind, file, backup);
        let reader = Self::get(host, &path)?;
        accept(reader.status()?, reader.length()?, file.size)?;
        Ok(reader)
    }
    pub(crate) fn status(&self) -> Response<Option<u32>> {
        self.request.header(WINHTTP_QUERY_STATUS_CODE)
    }
    pub(crate) fn length(&self) -> Response<Option<u32>> {
        self.request.header(WINHTTP_QUERY_CONTENT_LENGTH)
    }
    // 独立版只读取一个受限长度的 Location，校验完整目标后再自行发起新请求。
    #[allow(dead_code)] // 独立编译的沙箱测试器不使用软件更新。
    pub(crate) fn location(&self) -> Response<String> {
        let mut data = vec![0u16; 8192];
        let mut bytes = (data.len() * 2) as u32;
        // SAFETY: 同步查询，长度以字节为单位。返回值不包含结尾的 NUL。
        if unsafe {
            WinHttpQueryHeaders(
                self.request.0,
                WINHTTP_QUERY_LOCATION,
                null(),
                data.as_mut_ptr().cast(),
                &mut bytes,
                null_mut(),
            )
        } == 0
            || !bytes.is_multiple_of(2)
            || bytes == 0
            || bytes as usize >= data.len() * 2
        {
            return Err(Failure::Blocked);
        }
        String::from_utf16(&data[..bytes as usize / 2]).map_err(|_| Failure::Blocked)
    }
    pub(crate) fn get(host: &str, path: &str) -> Response<Self> {
        let host_w = wide(host);
        let path = wide(path);
        // SAFETY: 参数来自内置资源表。所有输入都是 NUL 结尾的 UTF-16，Windows 使用默认 TLS 验证。
        let (session, connection, request) = unsafe {
            let s = Handle::valid(WinHttpOpen(
                w!("NekoClip (Windows x64)"),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                null(),
                null(),
                0,
            ))?;
            if WinHttpSetTimeouts(s.0, 7000, 8000, 10000, 18000) == 0 {
                return Err(system_failure());
            }
            let c = Handle::valid(WinHttpConnect(s.0, host_w.as_ptr(), 443, 0))?;
            let r = Handle::valid(WinHttpOpenRequest(
                c.0,
                w!("GET"),
                path.as_ptr(),
                null(),
                null(),
                null(),
                WINHTTP_FLAG_SECURE | WINHTTP_FLAG_REFRESH,
            ))?;
            (s, c, r)
        };
        let reader = Self {
            request,
            _connection: connection,
            _session: session,
        };
        let r = &reader.request;
        r.option(
            WINHTTP_OPTION_DISABLE_FEATURE,
            WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION,
        )?;
        r.option(
            WINHTTP_OPTION_REDIRECT_POLICY,
            WINHTTP_OPTION_REDIRECT_POLICY_NEVER,
        )?;
        let header = if host == "api.github.com" {
            w!("Accept: application/vnd.github.raw+json\r\n")
        } else {
            w!("Accept: */*\r\n")
        };
        // SAFETY: 无请求体，未设置证书例外，未开启异步操作。
        unsafe {
            if WinHttpSendRequest(r.0, header, u32::MAX, null(), 0, 0, 0) == 0
                || WinHttpReceiveResponse(r.0, null_mut()) == 0
            {
                return Err(system_failure());
            }
        }
        Ok(reader)
    }
    pub(crate) fn read(&self, buffer: &mut [u8]) -> Response<usize> {
        let mut n = 0u32;
        let len = u32::try_from(buffer.len()).map_err(|_| Failure::Corrupt)?;
        // SAFETY: 缓冲区长度严格来自同一片可写内存，接口同步返回读取字节数。
        if unsafe { WinHttpReadData(self.request.0, buffer.as_mut_ptr().cast(), len, &mut n) } == 0
        {
            return Err(system_failure());
        }
        if n > len {
            return Err(Failure::Corrupt);
        }
        Ok(n as usize)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn redirect_tls_and_bad_length_do_not_enter_retry_path() {
        for code in [206, 301, 302, 307, 308, 401, 407] {
            assert_eq!(accept(Some(code), None, 17), Err(Failure::Blocked))
        }
        assert_eq!(accept(Some(200), Some(18), 17), Err(Failure::Corrupt));
        assert_eq!(accept(Some(200), None, 17), Ok(()));
        for code in [403, 408, 429, 503] {
            assert_eq!(accept(Some(code), None, 17), Err(Failure::Retry))
        }
        for family in [ImageKind::Cryptex, ImageKind::Personalized] {
            for file in family.files() {
                let (host, url) = address(family, *file, false);
                assert_eq!(host, "raw.githubusercontent.com");
                assert!(url.ends_with(&format!("Xcode_iOS_DDI_{}/{}", family.name(), file.name)));
                assert!(url.contains(catalog::REVISION));
                assert_eq!(address(family, *file, true).0, "api.github.com");
                assert!(address(family, *file, true).1.ends_with(file.blob));
            }
        }
    }
}
