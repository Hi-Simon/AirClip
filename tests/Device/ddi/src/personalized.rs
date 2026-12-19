// SPDX-License-Identifier: GPL-2.0-only
//! 旧系统的 PersonalizedDMG 路径。只接受本项目固定的清单和通过受信连接读到的硬件组合。
//! 复用 idevice 的标准请求映射和设备接口，传输签名请求仍走本项目的 Apple 专用 HTTPS 客户端。
use super::{Check, Session, State, apple, bundle, unlocked};
use bundle::catalog::{BUILD, PERSONALIZED};
use idevice::{
    mobile_image_mounter::ImageMounter,
    provider::RsdProvider,
    tss::{TSSRequest, select_build_identity},
};
use plist::{Dictionary, Value};
use sha2::{Digest, Sha256, Sha384};
use std::path::Path;
use zeroize::{Zeroize, Zeroizing};

const TYPE: &str = "Personalized";
const MOUNT: &str = "/System/Developer";
const DDI: &str = "DeveloperDiskImage";
const ENTRIES: [&str; 2] = ["PersonalizedDMG", "LoadableTrustCache"];
pub(crate) const DIFFERENT: &str = "映像清单没有与设备硬件相符的条目";
pub(crate) struct Identity {
    board: u64,
    chip: u64,
    product: String,
    row: Dictionary,
}
pub(crate) struct Prepared {
    image: Vec<u8>,
    cache: Vec<u8>,
    ticket: Zeroizing<Vec<u8>>,
}
impl Prepared {
    pub fn fingerprint(&self) -> [u8; 32] {
        Sha256::digest(self.ticket.as_slice()).into()
    }
}
fn row_manifest(row: &Dictionary) -> Check<&Dictionary> {
    row.get("Manifest")
        .and_then(Value::as_dictionary)
        .ok_or("缺少硬件映像清单")
}
fn component(row: &Dictionary, index: usize) -> Check<&[u8]> {
    let entry = row_manifest(row)?
        .get(ENTRIES[index])
        .and_then(Value::as_dictionary)
        .ok_or("清单缺少个性化组件")?;
    let info = entry
        .get("Info")
        .and_then(Value::as_dictionary)
        .ok_or("个性化映像缺少组件信息")?;
    if entry.get("Trusted").and_then(Value::as_boolean) != Some(true)
        || info.get("Personalize").and_then(Value::as_boolean) != Some(true)
        || info.get("Path").and_then(Value::as_string) != Some(PERSONALIZED[index + 1].name)
    {
        return Err("不接受未认证组件或异常文件名");
    }
    let expected = entry
        .get("Digest")
        .and_then(Value::as_data)
        .ok_or("缺少个性化映像摘要")?;
    if expected.len() != 48
        || PERSONALIZED[index + 1].digest.len() != 96
        || !expected
            .iter()
            .zip(PERSONALIZED[index + 1].digest.as_bytes().as_chunks::<2>().0)
            .all(|(v, p)| {
                std::str::from_utf8(p)
                    .ok()
                    .and_then(|h| u8::from_str_radix(h, 16).ok())
                    == Some(*v)
            })
    {
        return Err("个性化映像组件与校验表不符");
    }
    Ok(expected)
}
fn ids(values: &Dictionary) -> Check<(u64, u64)> {
    let num = |key: &str| {
        values
            .get(key)
            .and_then(Value::as_unsigned_integer)
            .filter(|n| *n <= u32::MAX as u64)
            .ok_or("缺少设备硬件标识")
    };
    let chip = num("ChipID")?;
    if chip == 0 {
        return Err("无效的设备硬件标识");
    }
    Ok((num("BoardId")?, chip))
}
fn select(manifest: &Dictionary, values: &Dictionary, product: &str) -> Check<Identity> {
    let (board, chip) = ids(values)?;
    if manifest
        .get("ProductBuildVersion")
        .and_then(Value::as_string)
        != Some(BUILD)
    {
        return Err("个性化构建不符");
    }
    let row = select_build_identity(manifest, board, chip, None).map_err(|_| DIFFERENT)?;
    if !product.starts_with("iPhone")
        || row.get("Ap,ProductType").and_then(Value::as_string) != Some(product)
    {
        return Err(DIFFERENT);
    }
    if row_manifest(row)?.len() != 2 {
        return Err("个性化组件不完整");
    }
    component(row, 0)?;
    component(row, 1)?;
    Ok(Identity {
        board,
        chip,
        product: product.to_owned(),
        row: row.clone(),
    })
}
fn manifest(dir: &Path) -> Check<Dictionary> {
    let data = bundle::pinned_file(dir, PERSONALIZED[0], None)?;
    plist::from_bytes(&data).map_err(|_| "个性化映像清单损坏")
}
fn contents(dir: &Path, identity: &Identity) -> Check<(Vec<u8>, Vec<u8>)> {
    let dmg = bundle::pinned_file(dir, PERSONALIZED[1], Some(component(&identity.row, 0)?))?;
    let trust = bundle::pinned_file(dir, PERSONALIZED[2], Some(component(&identity.row, 1)?))?;
    Ok((dmg, trust))
}
// 只允许传递构建身份、设备返回的必要签名参数和受信任清单中的两个映像组件。
// 不允许任何上游响应指定文件路径或额外签名项。
fn envelope(
    identity: &Identity,
    ecid: u64,
    nonce: &[u8],
    values: &Dictionary,
) -> Check<Zeroizing<Vec<u8>>> {
    if ecid == 0
        || !(16..=64).contains(&nonce.len())
        || ids(values)? != (identity.board, identity.chip)
    {
        return Err("手机签名参数不完整");
    }
    let mut req = TSSRequest::new();
    req.set_ap_img4_ticket(true);
    req.set_bb_ticket(true);
    req.add_common_tags(
        identity.board,
        identity.chip,
        ecid,
        Some(nonce.to_vec()),
        Some(vec![0; 20]),
    );
    let mut flags = Dictionary::new();
    for name in ["ApProductionMode", "ApSecurityMode", "ApSupportsImg4"] {
        flags.insert(name.into(), true.into());
    }
    flags.insert("ApSecurityDomain".into(), 1u64.into());
    let rules = row_manifest(&identity.row)?
        .get(ENTRIES[1])
        .and_then(Value::as_dictionary)
        .and_then(|e| e.get("Info"))
        .and_then(Value::as_dictionary)
        .and_then(|info| info.get("RestoreRequestRules"))
        .and_then(Value::as_array)
        .filter(|r| !r.is_empty())
        .ok_or("缺少映像签名规则")?;
    req.populate_from_manifest(&identity.row, &flags, Some(rules))
        .map_err(|_| "Apple 个性化请求构造失败")?;
    let mut out = Dictionary::new();
    out.insert("@HostPlatformInfo".into(), "windows".into());
    for key in [
        "@VersionInfo",
        "@UUID",
        "@ApImg4Ticket",
        "@BBTicket",
        "ApBoardID",
        "ApChipID",
        "ApECID",
        "ApNonce",
        "ApProductionMode",
        "ApSecurityDomain",
        "ApSecurityMode",
        "UID_MODE",
        "SepNonce",
        "PersonalizedDMG",
        "LoadableTrustCache",
    ] {
        out.insert(key.into(), req.remove(key).ok_or("映像签名字段不齐")?);
    }
    for key in [
        "Ap,OSLongVersion",
        "Ap,ProductType",
        "Ap,SDKPlatform",
        "Ap,TargetType",
        "Ap,SecurityDomain",
        "Ap,SecurityMode",
        "Ap,ProductionMode",
        "Ap,SupportsImg4",
    ] {
        if let Some(v) = values.get(key) {
            if !(v.as_boolean().is_some()
                || v.as_unsigned_integer().is_some()
                || v.as_string().is_some_and(|s| s.len() <= 80 && s.is_ascii()))
            {
                return Err("硬件签名字段类型不符");
            }
            out.insert(key.into(), v.clone());
        }
    }
    let mut data = Zeroizing::new(Vec::with_capacity(8192));
    let encoded = plist::to_writer_xml(&mut *data, &out);
    if let Some(Value::Data(mut v)) = out.remove("ApNonce") {
        v.zeroize()
    }
    encoded.map_err(|_| "个性化请求编码错误")?;
    if data.len() > 32768 {
        return Err("个性化请求超长");
    }
    Ok(data)
}

// 必须同时验证挂载点、类型及本次设备票据，与其他开发工具留下的映像区分。
fn which(rows: &[Value]) -> Check<State> {
    let mut found = State::Absent;
    for row in rows {
        let item = row.as_dictionary().ok_or("映像记录格式错误")?;
        let kind = item.get("DiskImageType").and_then(Value::as_string);
        let path = item.get("MountPath").and_then(Value::as_string);
        if item.get("IsMounted").and_then(Value::as_boolean) == Some(false) {
            continue;
        }
        if kind.is_none() && path.is_none() {
            return Err("无法辨认挂载记录");
        }
        if !matches!(kind, Some(TYPE | "Developer")) && path != Some(MOUNT) {
            continue;
        }
        if found != State::Absent || kind != Some(TYPE) || path != Some(MOUNT) {
            return Ok(State::OtherVersion);
        }
        found = State::TrialVersion;
    }
    Ok(found)
}
fn check_signature(expected: [u8; 32], sig: &[u8]) -> State {
    if (128..=131072).contains(&sig.len()) && <[u8; 32]>::from(Sha256::digest(sig)) == expected {
        State::TrialVersion
    } else {
        State::OtherVersion
    }
}
async fn checked(mounter: &mut ImageMounter, expected: [u8; 32]) -> Check<State> {
    let rows = mounter.copy_devices().await.map_err(|_| "挂载状态不可用")?;
    match which(&rows)? {
        State::TrialVersion => {
            let sig = Zeroizing::new(
                mounter
                    .lookup_image(TYPE)
                    .await
                    .map_err(|_| "无法核对本次个性化签名")?,
            );
            Ok(check_signature(expected, &sig))
        }
        state => Ok(state),
    }
}
impl<N: RsdProvider> Session<N> {
    async fn mount_service(&mut self) -> Check<ImageMounter> {
        self.link
            .mounter(&mut self.lock, &mut self.net, &mut self.rsd)
            .await
    }
    pub(crate) async fn personal_empty(&mut self) -> Check<()> {
        unlocked(&mut self.lock).await?;
        if self.board_visible()
            || self.mounted().await?
            || (self.install_supported() && self.state().await? != State::Absent)
        {
            return Err(super::OCCUPIED);
        }
        Ok(())
    }
    pub(crate) async fn match_personal(&mut self, dir: &Path, product: &str) -> Check<Identity> {
        self.personal_empty().await?;
        let values = self
            .mount_service()
            .await?
            .query_personalization_identifiers(None)
            .await
            .map_err(|_| "无法读取设备的个性化标识")?;
        select(&manifest(dir)?, &values, product)
    }
    pub(crate) async fn prepare_personal(
        &mut self,
        dir: &Path,
        identity: Identity,
        allowed: impl Fn() -> Check<()>,
    ) -> Check<Prepared> {
        self.personal_empty().await?;
        allowed()?;
        let (image, cache) = contents(dir, &identity)?;
        bundle::root(dir)?;
        let product = self
            .lock
            .get_value(Some("ProductType"), None)
            .await
            .map_err(|_| "设备类型查询失败")?;
        if product.as_string() != Some(&identity.product) {
            return Err(DIFFERENT);
        }
        let mut mounter = self.mount_service().await?;
        // 与 idevice 一致，优先查询手机针对本映像已有的个性化票据。未命中时重新打开服务。
        let ticket = match mounter
            .query_personalization_manifest(DDI, Sha384::digest(&image).to_vec())
            .await
        {
            Ok(ticket)
                if (128..=131072).contains(&ticket.len())
                    && ticket.first() == Some(&0x30)
                    && ticket.windows(4).take(18).any(|w| w == b"IM4M") =>
            {
                ticket
            }
            Ok(_) => return Err("设备已有个性化票据格式错误"),
            Err(_) => {
                drop(mounter);
                allowed()?;
                unlocked(&mut self.lock).await?;
                let ecid = self
                    .lock
                    .get_value(Some("UniqueChipID"), None)
                    .await
                    .map_err(|_| "芯片标识读取失败")?
                    .as_unsigned_integer()
                    .ok_or("芯片标识不可用")?;
                let mut mounter = self.mount_service().await?;
                let values = mounter
                    .query_personalization_identifiers(None)
                    .await
                    .map_err(|_| "无法复核设备硬件")?;
                let nonce = Zeroizing::new(
                    mounter
                        .query_nonce(Some(DDI))
                        .await
                        .map_err(|_| "签名随机数不可用")?,
                );
                let request = envelope(&identity, ecid, &nonce, &values)?;
                self.personal_empty().await?;
                apple::exchange(dir, request, true, &allowed).await?
            }
        };
        self.personal_empty().await?;
        allowed()?;
        Ok(Prepared {
            image,
            cache,
            ticket: Zeroizing::new(ticket),
        })
    }
    pub(crate) async fn load_personal(
        &mut self,
        request: Prepared,
        allowed: impl Fn() -> Check<()>,
        notify: impl FnMut(super::super::transport::UploadStage),
    ) -> Check<()> {
        self.personal_empty().await?;
        allowed()?;
        let mut mounter = self.mount_service().await?;
        let size = request.image.len();
        if size == 0 {
            return Err("个性化映像不能为空");
        }
        let progress = super::super::transport::Upload::default();
        let upload = async {
            mounter
                .upload_image_with_progress(
                    TYPE,
                    &request.image,
                    request.ticket.to_vec(),
                    |((index, _), ())| {
                        // idevice 0.1.68 的回调报告已写入的 64 KiB 分片下标，从 0 开始。
                        progress.written((index + 1).saturating_mul(64 * 1024).min(size));
                        std::future::ready(())
                    },
                    (),
                )
                .await
                .map_err(|_| "个性化映像未上传完成")?;
            progress.submitted();
            unlocked(&mut self.lock).await?;
            allowed()?;
            mounter
                .mount_image(TYPE, request.ticket.to_vec(), Some(request.cache), None)
                .await
                .map_err(|_| "设备未确认个性化映像挂载")
        };
        progress.supervise(upload, notify).await
    }
    pub(crate) async fn owned_image(&mut self, personal: Option<[u8; 32]>) -> Check<State> {
        match personal {
            None => self.state().await,
            Some(expected) => checked(&mut self.mount_service().await?, expected).await,
        }
    }
    pub(crate) async fn remove_owned(
        &mut self,
        personal: Option<[u8; 32]>,
        allowed: impl Fn() -> Check<()>,
    ) -> Check<()> {
        let Some(expected) = personal else {
            allowed()?;
            return self.remove().await;
        };
        unlocked(&mut self.lock).await?;
        let mut mounter = self.mount_service().await?;
        if checked(&mut mounter, expected).await? != State::TrialVersion {
            return Err("映像已变更，保留原状");
        }
        allowed()?;
        mounter
            .unmount_image(MOUNT)
            .await
            .map_err(|_| "设备未确认卸载本次个性化映像")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matching_point_type_and_ticket_are_mandatory() {
        let row = |name: &str, point: &str| {
            let mut m = Dictionary::new();
            m.insert("DiskImageType".into(), name.into());
            m.insert("MountPath".into(), point.into());
            Value::Dictionary(m)
        };
        assert_eq!(which(&[]), Ok(State::Absent));
        assert_eq!(which(&[row(TYPE, MOUNT)]), Ok(State::TrialVersion));
        for wrong in [
            vec![row(TYPE, "/other")],
            vec![row("Developer", MOUNT)],
            vec![row(TYPE, MOUNT), row(TYPE, MOUNT)],
        ] {
            assert_eq!(which(&wrong), Ok(State::OtherVersion));
        }
        assert!(which(&[Value::Dictionary(Dictionary::new())]).is_err());
        let sig = [0xab; 160];
        let mark = Sha256::digest(sig).into();
        assert_eq!(check_signature(mark, &sig), State::TrialVersion);
        assert_eq!(check_signature(mark, &[0xbb; 160]), State::OtherVersion);
        assert_eq!(check_signature(mark, &[]), State::OtherVersion);
    }

    #[test]
    #[ignore = "使用本地已核验的开发资源，模拟硬件和请求字段，不会与手机或 Apple 通信"]
    fn check_catalog_identities_offline() {
        let dir = std::path::PathBuf::from(std::env::var_os("NC_ASSET_LAB").unwrap())
            .join("DeveloperImages")
            .join(format!("Personalized-{BUILD}"));
        let manifest = manifest(&dir).unwrap();
        let mut matches = 0;
        let mut checked_payload = false;
        for row in manifest["BuildIdentities"].as_array().unwrap() {
            let Some(d) = row.as_dictionary() else {
                continue;
            };
            let Some(name) = d
                .get("Ap,ProductType")
                .and_then(Value::as_string)
                .filter(|s| s.starts_with("iPhone"))
            else {
                continue;
            };
            let number = |key: &str| {
                u64::from_str_radix(d[key].as_string().unwrap().trim_start_matches("0x"), 16)
                    .unwrap()
            };
            let mut data = Dictionary::new();
            data.insert("BoardId".into(), number("ApBoardID").into());
            data.insert("ChipID".into(), number("ApChipID").into());
            data.insert("Ap,Private".into(), "never-transmit".into());
            data.insert("PhoneName".into(), "never-transmit".into());
            let first = row_manifest(d).unwrap()[ENTRIES[0]]
                .as_dictionary()
                .unwrap();
            if first["Digest"].as_data().unwrap().len() != 48 {
                assert!(select(&manifest, &data, name).is_err());
                continue;
            }
            let id = select(&manifest, &data, name).unwrap();
            assert!(select(&manifest, &data, "iPhone999,99").is_err());
            if !checked_payload {
                let _ = contents(&dir, &id).unwrap();
                bundle::root(&dir).unwrap();
                checked_payload = true;
            }
            let out = envelope(&id, 0x1234, &[9; 32], &data).unwrap();
            let posted: Dictionary = plist::from_bytes(&out).unwrap();
            assert_eq!(posted.len(), 16);
            for component in ENTRIES {
                assert!(
                    posted[component]
                        .as_dictionary()
                        .unwrap()
                        .get("Info")
                        .is_none()
                );
            }
            assert!(posted["@ApImg4Ticket"].as_boolean().unwrap());
            assert!(!posted.contains_key("Ap,Private") && !posted.contains_key("PhoneName"));
            assert!(envelope(&id, 0, &[8; 32], &data).is_err());
            data.insert("ChipID".into(), 0xffffu64.into());
            assert!(select(&manifest, &data, name).is_err());
            assert!(envelope(&id, 1, &[8; 32], &data).is_err());
            matches += 1;
        }
        std::eprintln!("通过固定组件和构建检查的 iPhone 硬件记录数 {matches}");
        assert!(matches >= 40);
    }
}
