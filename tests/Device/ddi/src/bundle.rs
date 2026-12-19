// SPDX-License-Identifier: GPL-2.0-only
//! 只接受固定提交中的 27B52。清单里的任意路径都不能直接用于读文件。
use super::Check;
use idevice::cryptexd::Cryptex1Assets;
use plist::{Dictionary, Value};
use sha2::{Digest, Sha256, Sha384};
use std::{fs::File, io::Read, path::Path};

pub const ID: &str = "com.apple.MobileAsset.DDI";
pub const VERSION: &str = "27.2.52.0";
pub const ROOT_SHA: &str = "B0B1730ECBC7FF4505142C49F1295E6EDA6BCAED7E2C68C5BE91B5A11001F024";
const FILES: [(&str, usize, &str); 5] = [
    (
        "BuildManifest.plist",
        804097,
        "565DF5C2308871121C634151194C626C13C148EE0D6B2F83795386EAABC3C8EFB1079E5ED636470A6FA70E605C293F18",
    ),
    (
        "Image.dmg.cryptex_info",
        428,
        "852A4CF24B6D4B4BF942C31DA88BCA938F6E5F8B4F661096B80B4411944FA53485F3B2A1CE0F160348BBFA91D9D43B36",
    ),
    (
        "Image.dmg.root_hash",
        229,
        "326E563A2AFB2CDB5365F77DC6834B82BCB3982809E8DDA2DF1416C8887DAD295A42D22E28CFBE3703609556CA361B5C",
    ),
    (
        "Image.dmg.trustcache",
        1851,
        "B6A8BBADBD2F90A09215FE6CE61E7AE37EAA4C1914098120AE714BFF4095E4A9837C768C925959FBFDB82ADC81C000D1",
    ),
    (
        "Image.dmg",
        17239040,
        "BFC0F37B6ACED0DAC290B870C7813EB4B2656ACAA3E69238AB6AF24CAEB52581190DD3011F622F61A8F06A31D8AD04A7",
    ),
];

fn read(path: &Path, name: &str, max: usize) -> Check<Vec<u8>> {
    let source = path.join(name);
    let m = source
        .symlink_metadata()
        .map_err(|_| "缺少指定版本的本地文件")?;
    if !m.is_file() || m.len() > max as u64 {
        return Err("不接受链接或超长文件");
    }
    let mut file = File::open(&source).map_err(|_| "无法打开本地文件")?;
    let mut bytes = vec![0u8; m.len() as usize];
    file.read_exact(&mut bytes)
        .map_err(|_| "无法读完本地文件")?;
    if file.read(&mut [0u8; 1]).map_err(|_| "无法复核文件大小")? != 0 {
        return Err("本地文件大小发生变化");
    }
    Ok(bytes)
}

pub fn root(dir: &Path) -> Check<Vec<u8>> {
    let cert = read(dir, "AppleIncRootCertificate.cer", 8192)?;
    if format!("{:X}", Sha256::digest(&cert)) != ROOT_SHA {
        return Err("Apple PKI 官方根证书指纹不匹配");
    }
    Ok(cert)
}

fn pinned(dir: &Path, index: usize, expected: Option<&[u8]>) -> Check<Vec<u8>> {
    let (name, size, digest) = FILES[index];
    let data = read(dir, name, size)?;
    // 只计算一次 SHA-384，同时校对项目固定值和已验证的映像清单。
    let hash = Sha384::digest(&data);
    if data.len() != size
        || format!("{hash:X}") != digest
        || expected.is_some_and(|v| v != &hash[..])
    {
        return Err("本地文件与固定提交摘要不符");
    }
    Ok(data)
}

pub fn assets(dir: &Path) -> Check<Cryptex1Assets> {
    let manifest: Dictionary =
        plist::from_bytes(&pinned(dir, 0, None)?).map_err(|_| "无法解析 Apple 映像清单")?;
    if manifest
        .get("ProductBuildVersion")
        .and_then(Value::as_string)
        != Some("27B52")
    {
        return Err("开发者映像构建不符");
    }
    let identity = idevice::tss::select_cryptex_build_identity(&manifest)
        .map_err(|_| "清单缺少 Cryptex 身份")?;
    let entries = identity
        .get("Manifest")
        .and_then(Value::as_dictionary)
        .ok_or("无组件清单")?;
    let part = |key: &str, i: usize, personal: bool| -> Check<Vec<u8>> {
        let entry = entries
            .get(key)
            .and_then(Value::as_dictionary)
            .ok_or("缺少映像组件")?;
        let attrs = entry
            .get("Info")
            .and_then(Value::as_dictionary)
            .ok_or("缺少组件信息")?;
        if attrs.get("Path").and_then(Value::as_string) != Some(FILES[i].0)
            || attrs.get("Personalize").and_then(Value::as_boolean) != Some(personal)
        {
            return Err("组件路径或签名标记不一致");
        }
        let expected = entry
            .get("Digest")
            .and_then(Value::as_data)
            .ok_or("清单缺少组件摘要")?;
        pinned(dir, i, Some(expected))
    };
    let info = part("Cryptex1,CryptexInfoPlist", 1, true)?;
    let data: Dictionary = plist::from_bytes(&info).map_err(|_| "无法解析开发者映像属性")?;
    if data.get("CFBundleIdentifier").and_then(Value::as_string) != Some(ID)
        || data.get("CFBundleVersion").and_then(Value::as_string) != Some(VERSION)
        || data.get("RequiredMountPath").and_then(Value::as_string) != Some("/System/Developer")
        || data
            .get("DeveloperModeRequired")
            .and_then(Value::as_boolean)
            != Some(true)
    {
        return Err("不接受非指定开发者映像");
    }
    let bundle = Cryptex1Assets::from_parts(
        part("Cryptex1,GenericDmg", 4, false)?,
        part("Cryptex1,GenericTrustCache", 3, true)?,
        info,
        part("Cryptex1,GenericVolume", 2, true)?,
        identity.clone(),
    );
    if bundle.nonce_domain().ok() != Some(4) {
        return Err("映像签名域不符");
    }
    Ok(bundle)
}
