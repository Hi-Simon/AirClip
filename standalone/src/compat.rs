// SPDX-License-Identifier: GPL-2.0-only
//! 只读已经通过无线配对与身份核对的 Lockdown 连接。系统版本只用于选择已有服务。
use crate::{Fault, Result, bundle::catalog::ImageKind, endpoint::Connected};
use idevice::{RsdService, mobile_image_mounter::ImageMounter};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Release(u16, u16, u16);
fn component(s: &str) -> Option<u16> {
    (!s.is_empty()
        && s.len() <= 3
        && (s.len() == 1 || !s.starts_with('0'))
        && s.as_bytes().iter().all(u8::is_ascii_digit))
    .then(|| s.parse().ok())
    .flatten()
}
impl Release {
    pub(crate) fn parse(text: &str) -> Result<Self> {
        let mut parts = text.split('.');
        let major = component(parts.next().unwrap_or(""))
            .filter(|n| *n != 0)
            .ok_or(Fault::InvalidRelease)?;
        let minor = component(parts.next().unwrap_or("0")).ok_or(Fault::InvalidRelease)?;
        let patch = component(parts.next().unwrap_or("0")).ok_or(Fault::InvalidRelease)?;
        if parts.next().is_some() {
            return Err(Fault::InvalidRelease);
        }
        if major < 17 {
            return Err(Fault::LegacyRelease);
        }
        Ok(Self(major, minor, patch))
    }
    fn cryptex_allowed(self) -> bool {
        // iOS 26.4 之前即便有 cryptexd 也不能据此断定它能挂载开发映像。
        self >= Self(26, 4, 0)
    }
}
impl std::fmt::Display for Release {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.0, self.1)?;
        if self.2 != 0 {
            write!(f, ".{}", self.2)?;
        }
        Ok(())
    }
}
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Phone {
    pub release: Release,
    pub product: String,
}
fn product_valid(model: &str) -> bool {
    model
        .strip_prefix("iPhone")
        .and_then(|x| x.split_once(','))
        .is_some_and(|(first, second)| {
            [first, second]
                .iter()
                .all(|x| component(x).is_some_and(|n| n != 0))
        })
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Route {
    Existing,
    Image(ImageKind),
}

#[derive(Clone, Copy, Default)]
struct Services {
    board: bool,
    mounter: bool,
    cryptex: bool,
}
impl Services {
    fn select(self, release: Release) -> Result<Route> {
        if self.board {
            return Ok(Route::Existing);
        }
        // 两种路径都需要通过设备清单确认挂载及卸载状态。
        if !self.mounter {
            return Err(Fault::UnsupportedServices);
        }
        if release.0 >= 27 && self.cryptex {
            return Ok(Route::Image(ImageKind::Cryptex));
        }
        Ok(Route::Image(ImageKind::Personalized))
    }
}
impl Phone {
    pub async fn identify(conn: &mut Connected) -> Result<Self> {
        tokio::time::timeout(Duration::from_secs(10), async {
            let version = conn
                .lock
                .get_value(Some("ProductVersion"), None)
                .await
                .map_err(|_| Fault::Disconnected)?;
            let release = Release::parse(version.as_string().ok_or(Fault::InvalidRelease)?)?;
            let value = conn
                .lock
                .get_value(Some("ProductType"), None)
                .await
                .map_err(|_| Fault::Disconnected)?;
            let model = value
                .as_string()
                .filter(|s| product_valid(s))
                .ok_or(Fault::WrongPhone)?;
            if conn
                .rsd
                .properties
                .get("ProductType")
                .is_some_and(|v| v.as_string() != Some(model))
            {
                return Err(Fault::WrongPhone);
            }
            if let Some(v) = conn
                .rsd
                .properties
                .get("OSVersion")
                .and_then(plist::Value::as_string)
                && let Ok(other) = Release::parse(v)
                && other != release
            {
                return Err(Fault::InvalidRelease);
            }
            conn.link.scope.current()?;
            Ok(Self {
                release,
                product: model.to_owned(),
            })
        })
        .await
        .map_err(|_| Fault::Disconnected)?
    }
    pub fn route(&self, conn: &Connected) -> Result<Route> {
        Services {
            board: conn.board_visible(),
            mounter: conn
                .rsd
                .services
                .contains_key(ImageMounter::rsd_service_name().as_ref()),
            cryptex: conn.install_supported(),
        }
        .select(self.release)
    }
    pub fn can_use_generic(&self, conn: &Connected) -> bool {
        self.release.cryptex_allowed() && conn.install_supported()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accept_new_minor_and_patch_levels_without_new_builds() {
        for (raw, want) in [
            ("17", "17.0"),
            ("18.6.7", "18.6.7"),
            ("26.4", "26.4"),
            ("27.0", "27.0"),
            ("27.2.1", "27.2.1"),
            ("27.2.2", "27.2.2"),
            ("28.0.1", "28.0.1"),
            ("31.15.12", "31.15.12"),
        ] {
            assert_eq!(Release::parse(raw).unwrap().to_string(), want);
        }
        for v in [
            "0",
            "00",
            "27..1",
            "27.",
            "27.2.1.1",
            "27.2 beta",
            " 18",
            "9999.0",
            "27.0+",
            "27.2\n",
            "27.1/../",
            "２７.１",
            "27.02",
        ] {
            assert_eq!(Release::parse(v), Err(Fault::InvalidRelease));
        }
        assert_eq!(Release::parse("16.7.12"), Err(Fault::LegacyRelease));
        assert!(product_valid("iPhone18,2"));
        for model in [
            "iPad14,6",
            "iPhone",
            "iPhone0,8",
            "iPhone8,",
            "iPhoneX,1",
            "iPhone18,1x",
            "iPhone18,1,2",
        ] {
            assert!(!product_valid(model))
        }
    }
    #[test]
    fn release_and_service_matrix() {
        let all = Services {
            board: false,
            mounter: true,
            cryptex: true,
        };
        for (version, expected, can_generic) in [
            ("17.0", ImageKind::Personalized, false),
            ("17.5.1", ImageKind::Personalized, false),
            ("18.7.3", ImageKind::Personalized, false),
            ("26.3.9", ImageKind::Personalized, false),
            ("26.4", ImageKind::Personalized, true),
            ("26.6.1", ImageKind::Personalized, true),
            ("27", ImageKind::Cryptex, true),
            ("27.2.2", ImageKind::Cryptex, true),
            ("28.1", ImageKind::Cryptex, true),
        ] {
            let ios = Release::parse(version).unwrap();
            assert_eq!(all.select(ios), Ok(Route::Image(expected)));
            assert_eq!(ios.cryptex_allowed(), can_generic);
            assert_eq!(
                Services {
                    cryptex: false,
                    ..all
                }
                .select(ios),
                Ok(Route::Image(ImageKind::Personalized))
            );
            assert_eq!(
                Services::default().select(ios),
                Err(Fault::UnsupportedServices)
            );
            assert_eq!(
                Services {
                    board: true,
                    ..Services::default()
                }
                .select(ios),
                Ok(Route::Existing)
            );
        }
    }
}
