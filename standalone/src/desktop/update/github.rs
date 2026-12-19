// SPDX-License-Identifier: GPL-2.0-only
//! 通过公开发布页检查正式版。无需 GitHub 账号、API 令牌或浏览器 Cookie。
use super::{Error, Result, Version, package};
use crate::images::https::Reader;
use std::{
    io::Write,
    time::{Duration, Instant},
};

const REPO: &str = "/Hi-Simon/NekoClip/releases/";
const TAG: &str = "https://github.com/Hi-Simon/NekoClip/releases/tag/";
const CDN: &[&str] = &[
    "release-assets.githubusercontent.com",
    "objects.githubusercontent.com",
];
const DEADLINE: Duration = Duration::from_secs(180);

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Release {
    pub version: Version,
    tag: String,
}

impl Release {
    fn parse(location: &str) -> Result<Self> {
        let tag = location.strip_prefix(TAG).ok_or(Error::Source)?;
        let major = tag.strip_prefix('v').ok_or(Error::Source)?;
        // 兼容早期独立版的 v0.9.4-desktop.3 标签。这些旧包不进入自动安装流。
        let base = match major.split_once("-desktop.") {
            Some((ver, n))
                if !n.is_empty() && n.len() <= 5 && n.bytes().all(|c| c.is_ascii_digit()) =>
            {
                ver
            }
            None => major,
            _ => return Err(Error::Source),
        };
        let version = Version::parse(base).ok_or(Error::Source)?;
        Ok(Self {
            version,
            tag: tag.into(),
        })
    }
    fn asset(&self) -> String {
        format!("NekoClip-{}-Desktop-x64.nku", self.version)
    }
}

fn destination(location: &str) -> Result<(&str, String)> {
    if location.len() > 8190
        || !location
            .bytes()
            .all(|c| c.is_ascii_graphic() && !matches!(c, b'\\' | b'#'))
    {
        return Err(Error::Source);
    }
    let (host, tail) = location
        .strip_prefix("https://")
        .and_then(|x| x.split_once('/'))
        .ok_or(Error::Source)?;
    if !CDN.contains(&host) || tail.is_empty() || tail.starts_with('/') {
        return Err(Error::Source);
    }
    Ok((host, format!("/{tail}")))
}

fn response(host: &str, path: &str) -> Result<(u32, Reader)> {
    let reader = Reader::get(host, path).map_err(|_| Error::Network)?;
    let code = reader
        .status()
        .map_err(|_| Error::Network)?
        .ok_or(Error::Network)?;
    match code {
        301 | 302 | 303 | 307 | 308 | 200 => Ok((code, reader)),
        404 => Err(Error::Missing),
        _ => Err(Error::Network),
    }
}

pub(super) fn latest() -> Result<Release> {
    let (code, reader) = response("github.com", &format!("{REPO}latest"))?;
    if code == 200 {
        return Err(Error::Source);
    }
    Release::parse(&reader.location().map_err(|_| Error::Source)?)
}

fn asset(release: &Release, file: &str, cancelled: &impl Fn() -> bool) -> Result<Reader> {
    let mut host = String::from("github.com");
    let mut path = format!("{REPO}download/{}/{file}", release.tag);
    for _ in 0..4 {
        if cancelled() {
            return Err(Error::Stopped);
        }
        let (code, reader) = response(&host, &path)?;
        if code == 200 {
            return Ok(reader);
        }
        let location = reader.location().map_err(|_| Error::Source)?;
        let (next, url) = destination(&location)?;
        host = next.to_owned();
        path = url;
    }
    Err(Error::Source)
}

pub(super) fn download(
    release: &Release,
    output: &mut impl Write,
    cancelled: impl Fn() -> bool,
) -> Result<()> {
    let started = Instant::now();
    let reader = asset(release, &release.asset(), &cancelled)?;
    let expected = reader.length().map_err(|_| Error::Network)?.map(u64::from);
    if expected.is_some_and(|n| n == 0 || n > package::MAX) {
        return Err(Error::Signature);
    }
    let mut buf = vec![0; 64 * 1024];
    let mut total = 0;
    loop {
        if cancelled() {
            return Err(Error::Stopped);
        }
        if started.elapsed() > DEADLINE {
            return Err(Error::Network);
        }
        let n = reader.read(&mut buf).map_err(|_| Error::Network)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > package::MAX {
            return Err(Error::Signature);
        }
        output.write_all(&buf[..n])?;
    }
    if total == 0 || expected.is_some_and(|n| n != total) {
        return Err(Error::Network);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accept_only_exact_repository_and_stable_versions() {
        for (name, v) in [
            ("v0.9.4-desktop.3", [0, 9, 4]),
            ("v0.10.0", [0, 10, 0]),
            ("v1.2.30", [1, 2, 30]),
        ] {
            let r = Release::parse(&format!("{TAG}{name}")).unwrap();
            assert_eq!(r.version, Version(v));
            assert_eq!(r.asset(), format!("NekoClip-{}-Desktop-x64.nku", r.version));
        }
        for x in [
            "v0.9.8-rc1",
            "v0.9.8+beta",
            "main",
            "v1.2.3/xx",
            "v01.2.3",
            "v1.2.3?x",
            "v1.2.3-desktop.",
            "v1.2.3-desktop.2/foo",
            "v1.2.3\r\n",
            "v1.2.3%2f",
            "v+1.2.3",
        ] {
            assert!(Release::parse(&format!("{TAG}{x}")).is_err(), "{x}");
        }
        assert!(Release::parse("https://github.com/Someone/NekoClip/releases/tag/v9.9.9").is_err());
    }
    #[test]
    fn only_exact_https_asset_hosts_with_no_auth_or_fragment() {
        assert!(destination("https://release-assets.githubusercontent.com/x?y=4%2B2&z=1").is_ok());
        for s in [
            "http://objects.githubusercontent.com/a",
            "https://objects.githubusercontent.com.evil/x",
            "https://x@objects.githubusercontent.com/x",
            "https://objects.githubusercontent.com:443/x",
            "https://objects.githubusercontent.com\\x/y",
            "https://github.com/x",
            "//localhost/a",
            "https://objects.githubusercontent.com/x\r\nA:1",
            "https://objects.githubusercontent.com/x#y",
            "https://objects.githubusercontent.com//other",
            "https://127.0.0.1/",
        ] {
            assert!(destination(s).is_err());
        }
    }
    #[test]
    #[ignore = "显式联网复核公开发布页及小型校验文件，不执行下载内容"]
    fn public_github() {
        let current = latest().expect("GitHub 发布标签");
        eprintln!("GitHub 最新发布 {}", current.tag);
        let historic = Release::parse(&format!("{TAG}v0.9.4-desktop.3")).unwrap();
        let file = "NekoClip-0.9.4-desktop.3-Setup-x64.exe.sha256";
        let data = asset(&historic, file, &|| false).expect("GitHub 发布附件");
        let mut buf = [0; 512];
        let mut len = 0;
        loop {
            let n = data.read(&mut buf[len..]).unwrap();
            if n == 0 {
                break;
            }
            len += n;
            assert!(len < buf.len());
        }
        let parts = std::str::from_utf8(&buf[..len])
            .unwrap()
            .trim_start_matches('\u{feff}')
            .split_whitespace()
            .collect::<Vec<_>>();
        assert_eq!(parts[0].len(), 64);
        assert!(parts[0].bytes().all(|c| c.is_ascii_hexdigit()));
        assert!(parts.last().is_some_and(|x| x.ends_with("Setup-x64.exe")));
        eprintln!("已核对公开校验文件格式，{} 字节", len);
    }
}
