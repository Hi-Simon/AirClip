// SPDX-License-Identifier: GPL-2.0-only
//! 只用 Apple PKI 根证书验证 gs.apple.com。不跟随重定向，不使用明文 HTTP。
use super::{Check, bundle};
use std::{path::Path, sync::Arc, time::Duration};
use tokio::{net::TcpStream, time::timeout};
use tokio_rustls::{
    TlsConnector,
    client::TlsStream,
    rustls::{self, pki_types::ServerName},
};
const SITE: &str = "gs.apple.com";

pub async fn connect(dir: &Path) -> Check<TlsStream<TcpStream>> {
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(bundle::root(dir)?.into())
        .map_err(|_| "Apple 根证书格式错误")?;
    #[expect(deprecated, reason = "与项目当前 rustls 依赖保持一致")]
    let provider = rustls::crypto::ring::default_provider();
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .map_err(|_| "没有可用的安全协议")?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let conn = timeout(Duration::from_secs(12), TcpStream::connect((SITE, 443)))
        .await
        .map_err(|_| "Apple 签名服务器连接超时")?
        .map_err(|_| "无法连接 Apple 签名服务器")?;
    let target = ServerName::try_from(SITE).map_err(|_| "签名地址不正确")?;
    let stream = timeout(
        Duration::from_secs(12),
        TlsConnector::from(Arc::new(config)).connect(target, conn),
    )
    .await
    .map_err(|_| "Apple TLS 握手超时")?
    .map_err(
        |e| match e.get_ref().and_then(|x| x.downcast_ref::<rustls::Error>()) {
            Some(rustls::Error::InvalidCertificate(reason)) => {
                use rustls::CertificateError as C;
                match reason {
                    C::UnknownIssuer => "签名服务器信任链不匹配",
                    C::Expired | C::ExpiredContext { .. } => "签名服务器证书过期",
                    C::NotValidForName | C::NotValidForNameContext { .. } => "签名服务器域名不匹配",
                    _ => "签名服务器证书无效",
                }
            }
            _ => "签名服务器 TLS 未通过",
        },
    )?;
    Ok(stream)
}

use idevice::{cryptexd::Cryptex1Assets, tss::TSSRequest};
use plist::{Dictionary, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use zeroize::{Zeroize, Zeroizing};

const MAX: usize = 256 * 1024;
// 采用 idevice 的清单映射，仅取构造 DDI 签名所需字段。上游 send() 使用 HTTP，不能直接调用。
fn envelope(assets: &Cryptex1Assets, ids: &Dictionary, nonce: &[u8]) -> Check<Zeroizing<Vec<u8>>> {
    if !(16..=64).contains(&nonce.len()) {
        return Err("手机返回的签名随机数长度异常");
    }
    let mut req = TSSRequest::new();
    req.add_cryptex1_tags(&assets.build_identity, ids, nonce)
        .map_err(|_| "无法构造指定映像签名请求")?;
    let mut clean = Dictionary::new();
    clean.insert("@HostPlatformInfo".into(), "windows".into());
    for name in [
        "@VersionInfo",
        "@UUID",
        "@Cryptex1,Ticket",
        "Cryptex1,ChipID",
        "Cryptex1,ProductClass",
        "Cryptex1,Type",
        "Cryptex1,SubType",
        "Cryptex1,UseProductClass",
        "Cryptex1,NonceDomain",
        "Cryptex1,Version",
        "Cryptex1,PreauthorizationVersion",
        "Cryptex1,ProductionMode",
        "Cryptex1,UniqueTagList",
        "Cryptex1,UDID",
        "Cryptex1,Nonce",
        "Cryptex1,GenericTrustCache",
        "Cryptex1,CryptexInfoPlist",
        "Cryptex1,GenericVolume",
    ] {
        clean.insert(name.into(), req.remove(name).ok_or("签名请求字段不齐")?);
    }
    let mut out = Zeroizing::new(Vec::with_capacity(32 * 1024));
    let encoded = plist::to_writer_xml(&mut *out, &clean);
    for key in ["Cryptex1,UDID", "Cryptex1,Nonce"] {
        if let Some(Value::Data(mut v)) = clean.remove(key) {
            v.zeroize();
        }
    }
    encoded.map_err(|_| "签名请求编码失败")?;
    if out.len() > 32 * 1024 {
        return Err("拒绝超长签名请求");
    }
    Ok(out)
}

// 离线校验使用虚拟字段，不访问手机或苹果服务器。
pub fn check_fields(assets: &Cryptex1Assets) -> Check<()> {
    let mut demo = Dictionary::new();
    demo.insert("img4_chip_cpro".into(), true.into());
    demo.insert("img4_chip_chip".into(), 1_u64.into());
    demo.insert("img4_chip_ecid".into(), 2_u64.into());
    demo.insert("unknown".into(), "not-for-export".into());
    let encoded = envelope(assets, &demo, &[0x42; 32])?;
    let data: Dictionary = plist::from_bytes(&encoded).map_err(|_| "离线签名格式解析失败")?;
    if data.contains_key("unknown")
        || data.contains_key("Cryptex1,GenericDmg")
        || data.len() != 19
        || data
            .get("Cryptex1,UDID")
            .and_then(Value::as_data)
            .map(<[u8]>::len)
            != Some(16)
        || data
            .keys()
            .any(|k| !(k.starts_with('@') || k.starts_with("Cryptex1,")))
    {
        return Err("签名字段范围异常");
    }
    Ok(())
}

fn ticket_for(body: &[u8], personalized: bool) -> Check<Vec<u8>> {
    let Some(plist) = body.strip_prefix(b"STATUS=0&MESSAGE=SUCCESS&REQUEST_STRING=") else {
        if let Some(code) = body
            .strip_prefix(b"STATUS=")
            .and_then(|s| s.split(|x| *x == b'&').next())
            .filter(|s| s.len() <= 6 && s.iter().all(u8::is_ascii_digit))
        {
            println!("Apple 签名状态码 {}", String::from_utf8_lossy(code));
        }
        return Err("Apple 未返回成功的个性化签名");
    };
    let mut res: Dictionary = plist::from_bytes(plist).map_err(|_| "无法解析 Apple 签名响应")?;
    let selected = if personalized {
        res.remove("ApImg4Ticket")
    } else {
        res.remove("Cryptex1,Ticket")
            .or_else(|| res.remove("ApImg4Ticket"))
    };
    match selected {
        Some(Value::Data(data))
            if (128..=131072).contains(&data.len())
                && data.first() == Some(&0x30)
                && data.windows(4).take(18).any(|w| w == b"IM4M") =>
        {
            Ok(data)
        }
        _ => Err("响应缺少有效结构的签名票据"),
    }
}

// 只解析一次 POST 的响应。没有代理、重试、重定向或向其他主机回送正文。
fn decode(raw: &[u8], closed: bool) -> Check<Option<Zeroizing<Vec<u8>>>> {
    if raw.len() > MAX {
        return Err("签名响应过长");
    }
    let Some(end) = raw.windows(4).position(|x| x == b"\r\n\r\n") else {
        if closed || raw.len() > 16384 {
            return Err("签名服务器响应头不完整");
        }
        return Ok(None);
    };
    if end > 16384 {
        return Err("签名服务器响应头异常");
    }
    let mut headers = std::str::from_utf8(&raw[..end])
        .map_err(|_| "签名服务器响应格式错误")?
        .split("\r\n");
    let status = headers
        .next()
        .ok_or("无响应状态")?
        .split_whitespace()
        .collect::<Vec<_>>();
    if !matches!(status.first(), Some(&"HTTP/1.1" | &"HTTP/1.0")) || status.get(1) != Some(&"200") {
        if let Some(code) = status
            .get(1)
            .filter(|k| k.len() == 3 && k.as_bytes().iter().all(u8::is_ascii_digit))
        {
            println!("签名服务 HTTP 状态 {code}");
        }
        return Err("签名服务未成功应答，已禁止重定向");
    }
    let mut length = None;
    let mut chunked = false;
    for h in headers {
        let (k, v) = h.split_once(':').ok_or("签名响应头无效")?;
        if k.eq_ignore_ascii_case("content-length") {
            if length.is_some() {
                return Err("重复的正文长度");
            }
            length = Some(
                v.trim()
                    .parse::<usize>()
                    .ok()
                    .filter(|n| *n <= MAX)
                    .ok_or("签名正文长度异常")?,
            );
        }
        if k.eq_ignore_ascii_case("transfer-encoding") {
            if chunked || !v.trim().eq_ignore_ascii_case("chunked") {
                return Err("签名响应编码不支持");
            }
            chunked = true;
        }
    }
    let mut body = &raw[end + 4..];
    if chunked {
        if length.is_some() {
            return Err("签名响应长度冲突");
        }
        let mut out = Zeroizing::new(Vec::new());
        while let Some(i) = body.windows(2).position(|v| v == b"\r\n") {
            let n = std::str::from_utf8(&body[..i])
                .ok()
                .and_then(|s| usize::from_str_radix(s, 16).ok())
                .filter(|n| *n <= MAX)
                .ok_or("分块长度无效")?;
            body = &body[i + 2..];
            if body.len() < n + 2 {
                break;
            }
            if &body[n..n + 2] != b"\r\n" {
                return Err("分块边界无效");
            }
            if n == 0 {
                if body.len() != 2 {
                    return Err("分块响应存在多余内容");
                }
                return Ok(Some(out));
            }
            out.extend_from_slice(&body[..n]);
            body = &body[n + 2..];
        }
    } else if let Some(n) = length {
        if body.len() > n {
            return Err("签名响应超出声明的正文长度");
        }
        if body.len() == n {
            return Ok(Some(Zeroizing::new(body.to_vec())));
        }
    } else if closed {
        return Ok(Some(Zeroizing::new(body.to_vec())));
    }
    if closed {
        return Err("签名响应提前中断");
    }
    Ok(None)
}

pub async fn sign(
    dir: &Path,
    assets: &Cryptex1Assets,
    ids: &Dictionary,
    nonce: &[u8],
    still_allowed: impl Fn() -> Check<()>,
) -> Check<Vec<u8>> {
    exchange(dir, envelope(assets, ids, nonce)?, false, still_allowed).await
}
pub(crate) async fn exchange(
    dir: &Path,
    request: Zeroizing<Vec<u8>>,
    personalized: bool,
    still_allowed: impl Fn() -> Check<()>,
) -> Check<Vec<u8>> {
    still_allowed()?;
    let mut stream = connect(dir).await?;
    // TLS 建立期间可能发生切网、锁屏或撤销。请求头与个性化材料分开确认。
    still_allowed()?;
    let head = format!(
        "POST /TSS/controller?action=2 HTTP/1.1\r\nHost: gs.apple.com\r\nUser-Agent: InetURL/1.0\r\nContent-Type: text/xml; charset=\"utf-8\"\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        request.len()
    );
    println!("已验证 Apple 签名服务器，正在提交本次 DDI 个性化签名请求");
    stream
        .write_all(head.as_bytes())
        .await
        .map_err(|_| "发送签名请求头失败")?;
    still_allowed()?;
    stream
        .write_all(&request)
        .await
        .map_err(|_| "提交签名请求中断")?;
    stream.flush().await.map_err(|_| "签名连接中断")?;
    drop(request);
    let mut reply = Zeroizing::new(Vec::with_capacity(MAX + 8192));
    let mut buf = Zeroizing::new(vec![0u8; 8192]);
    loop {
        let size = stream
            .read(&mut buf[..])
            .await
            .map_err(|_| "Apple 签名服务连接中断")?;
        reply.extend_from_slice(&buf[..size]);
        if let Some(body) = decode(&reply, size == 0)? {
            return ticket_for(&body, personalized);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn require_ticket_envelope() {
        let mut body = b"STATUS=0&MESSAGE=SUCCESS&REQUEST_STRING=".to_vec();
        let prefix = body.len();
        let mut d = Dictionary::new();
        d.insert("Cryptex1,Ticket".into(), Value::Data(vec![0; 135]));
        plist::to_writer_xml(&mut body, &d).unwrap();
        assert!(ticket_for(&body, false).is_err());
        body.truncate(prefix);
        let mut synthetic = vec![0; 135];
        synthetic[0] = 0x30;
        synthetic[8..12].copy_from_slice(b"IM4M");
        d.insert("Cryptex1,Ticket".into(), Value::Data(synthetic.clone()));
        plist::to_writer_xml(&mut body, &d).unwrap();
        assert_eq!(ticket_for(&body, false).unwrap(), synthetic);
        assert!(ticket_for(&body, true).is_err());
        body.truncate(prefix);
        d.clear();
        d.insert("ApImg4Ticket".into(), Value::Data(synthetic.clone()));
        plist::to_writer_xml(&mut body, &d).unwrap();
        assert_eq!(ticket_for(&body, true).unwrap(), synthetic);
    }
    #[test]
    fn framing() {
        for (raw,closed) in [
            (b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nDATA".as_slice(),false),
            (b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nDA\r\n2\r\nTA\r\n0\r\n\r\n",false),
            (b"HTTP/1.0 200 OK\r\n\r\nDATA",true)
        ]{
            assert_eq!(decode(raw,closed).unwrap().unwrap().as_slice(),b"DATA");
            assert!(decode(&raw[..raw.len()-1],false).unwrap().is_none());
        }
    }
    #[test]
    fn refusal() {
        for raw in [
            b"HTTP/1.1 302 Moved\r\nLocation: http://example.invalid\r\n\r\n".as_slice(),
            b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nA",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Length: 0\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nFFFFFFFFFFFF\r\n",
        ] {
            assert!(decode(raw, true).is_err());
        }
        assert!(ticket_for(b"STATUS=1&MESSAGE=REJECTED", false).is_err());
        assert!(ticket_for(b"STATUS=0&MESSAGE=SUCCESS&REQUEST_STRING=bad", false).is_err());
    }
}
