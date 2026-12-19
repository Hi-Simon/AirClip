// SPDX-License-Identifier: GPL-2.0-only
//! 使用一次性测试密钥和虚构的配对、设置。没有任何测试公钥进入发行版。
use super::{
    package::{FILES, Package},
    storage::{Prefs, Root},
    *,
};
use flate2::{Compression, write::ZlibEncoder};
use ring::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING as ALG, EcdsaKeyPair, KeyPair},
};
use sha2::{Digest, Sha256};
use std::{fs, io::Write, path::Path};

static NEXT: AtomicU32 = AtomicU32::new(0);
const OLD: Version = Version([0, 9, 8]);
const NEW: Version = Version([0, 9, 9]);

struct Lab {
    base: PathBuf,
    root: Root,
    data: PathBuf,
    key: EcdsaKeyPair,
}
fn scratch() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("update-tests")
}
impl Lab {
    fn new() -> Self {
        fs::create_dir_all(scratch()).unwrap();
        let base = scratch().join(format!(
            "AirClip-更新 单测-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&base).unwrap();
        let app = base.join("安装 目录");
        fs::create_dir_all(app.join("licenses")).unwrap();
        for (i, name) in FILES.iter().enumerate() {
            fs::write(app.join(name), format!("旧成员{i}")).unwrap();
        }
        let data = base.join("AirClip/Desktop/v1");
        fs::create_dir_all(data.join("DeveloperImages")).unwrap();
        for name in [
            "wireless-pair.v1",
            "settings-v3.dpapi",
            "settings-v2.dpapi",
            "DeveloperImages/synthetic",
        ] {
            fs::write(data.join(name), format!("虚构保留内容 {name}")).unwrap();
        }
        let root = Root::at(&app).unwrap();
        root.prepare().unwrap();
        let rand = SystemRandom::new();
        let pk = EcdsaKeyPair::generate_pkcs8(&ALG, &rand).unwrap();
        let key = EcdsaKeyPair::from_pkcs8(&ALG, pk.as_ref(), &rand).unwrap();
        Self {
            base,
            root,
            data,
            key,
        }
    }
    fn public(&self) -> &[u8] {
        self.key.public_key().as_ref()
    }
    fn payload(&self, v: Version) -> Vec<u8> {
        self.make(v, false, false)
    }
    fn make(&self, v: Version, bad_digest: bool, extra: bool) -> Vec<u8> {
        let mut header = package::MAGIC.to_vec();
        for n in v.0 {
            header.extend(n.to_le_bytes())
        }
        let mut zip = ZlibEncoder::new(Vec::new(), Compression::fast());
        let mut members = Vec::new();
        for i in 0..FILES.len() {
            let data = format!("新成员{i}").into_bytes();
            members.extend((data.len() as u32).to_le_bytes());
            members.extend(Sha256::digest(&data));
            zip.write_all(&data).unwrap();
        }
        if extra {
            zip.write_all(b"not another path").unwrap()
        }
        let blob = zip.finish().unwrap();
        header.extend((blob.len() as u32).to_le_bytes());
        header.extend(Sha256::digest(&blob));
        if bad_digest {
            members[10] ^= 1
        }
        header.extend(members);
        assert_eq!(header.len(), package::HEADER);
        let sig = self.key.sign(&SystemRandom::new(), &header).unwrap();
        header.extend(sig.as_ref());
        header.extend(blob);
        header
    }
    fn stage(&self, blob: &[u8]) -> Result<()> {
        self.root.stage(
            OLD,
            NEW,
            self.public(),
            |f| Ok(f.write_all(blob)?),
            || false,
        )
    }
    fn signed(&self) -> Package {
        self.stage(&self.payload(NEW)).unwrap();
        self.root.bundle(self.public()).unwrap()
    }
    fn assert_content(&self, new: bool) {
        for (i, name) in FILES.iter().enumerate() {
            assert_eq!(
                fs::read_to_string(self.root.base.join(name)).unwrap(),
                format!("{}成员{i}", if new { "新" } else { "旧" })
            );
        }
        for name in [
            "wireless-pair.v1",
            "settings-v3.dpapi",
            "settings-v2.dpapi",
            "DeveloperImages/synthetic",
        ] {
            assert_eq!(
                fs::read_to_string(self.data.join(name)).unwrap(),
                format!("虚构保留内容 {name}")
            );
        }
    }
}
impl Drop for Lab {
    fn drop(&mut self) {
        assert!(self.base.parent() == Some(scratch().as_path()));
        fs::remove_dir_all(&self.base).unwrap();
    }
}

#[test]
fn numeric_versions_and_probe_round_trip() {
    assert!(Version::parse("0.10.0").unwrap() > NEW);
    assert!(Version::parse("0.9.11").unwrap() > NEW);
    for ver in [
        "0.0.0", "01.1.1", "1.02.3", "1.0.0-rc", "1.0", "1.0.000", "1.0.0.1", "1.0.-1", "1000.1.0",
        "1..0",
    ] {
        assert_eq!(Version::parse(ver), None);
    }
    assert_ne!(install::probe_code(NEW), install::probe_code(OLD));
    assert_eq!(package::public_key().unwrap().len(), 65);
}

#[test]
fn fresh_throttle_opt_out_retry_and_clock_rollback() {
    let lab = Lab::new();
    let mut p = Prefs::load(&lab.data).unwrap();
    assert!(p.due_now(1));
    p.checked(1, true);
    p.save(&lab.data).unwrap();
    p = Prefs::load(&lab.data).unwrap();
    assert!(!p.due_now(86400));
    assert!(p.due_now(86401));
    p.checked(10000, false);
    assert!(!p.due_now(17199));
    assert!(p.due_now(17200));
    p.checked(90000, true);
    assert!(p.due_now(0));
    p.automatic = false;
    p.save(&lab.data).unwrap();
    assert!(!Prefs::load(&lab.data).unwrap().due_now(u64::MAX));
    fs::write(lab.data.join(storage::PREF), b"malformed").unwrap();
    assert!(Prefs::load(&lab.data).is_err());
    lab.assert_content(false);
}

#[test]
fn mapping_receipt_stops_install_even_if_unreadable() {
    let lab = Lab::new();
    let marker = lab.data.join("wireless-ddi.pending");
    assert!(storage::can_install(&lab.data));
    fs::write(&marker, b"dummy").unwrap();
    assert!(!storage::can_install(&lab.data));
    fs::remove_file(&marker).unwrap();
    fs::create_dir(&marker).unwrap();
    assert!(!storage::can_install(&lab.data));
}

#[test]
fn actual_replacement_retains_pairing_and_settings() {
    let lab = Lab::new();
    fs::write(lab.root.base.join("自定义文件"), b"keep").unwrap();
    let mut pkg = lab.signed();
    install::transaction(&lab.root, &mut pkg, |p, v| {
        assert_eq!(p, lab.root.file(0));
        assert_eq!(v, NEW);
        lab.assert_content(true);
        Ok(())
    })
    .unwrap();
    lab.assert_content(true);
    assert_eq!(fs::read(lab.root.base.join("自定义文件")).unwrap(), b"keep");
    assert!(!lab.root.backup(0).exists());
}

#[test]
fn failed_health_restores_every_member() {
    let lab = Lab::new();
    let mut pkg = lab.signed();
    assert_eq!(
        install::transaction(&lab.root, &mut pkg, |_, _| {
            lab.assert_content(true);
            Err(Error::Probe)
        }),
        Err(Error::Probe)
    );
    lab.assert_content(false);
}

#[test]
fn held_program_rolls_back_docs_after_partial_install() {
    let lab = Lab::new();
    let mut pkg = lab.signed();
    let _busy = storage::locked(&lab.root.file(0)).unwrap();
    assert_eq!(
        install::transaction(&lab.root, &mut pkg, |_, _| panic!("不应启动")),
        Err(Error::Disk)
    );
    lab.assert_content(false);
}

#[test]
fn old_same_version_or_mismatched_tag_never_staged() {
    let lab = Lab::new();
    for ver in [OLD, Version([0, 8, 0])] {
        assert_eq!(
            lab.root
                .stage(OLD, ver, lab.public(), |_| panic!("不应下载"), || false),
            Err(Error::Signature)
        );
    }
    assert_eq!(lab.stage(&lab.payload(OLD)), Err(Error::Signature));
    assert_eq!(
        lab.stage(&lab.payload(Version([0, 10, 0]))),
        Err(Error::Signature)
    );
    assert!(!lab.root.ready().unwrap());
    lab.assert_content(false);
}

#[test]
fn corrupted_header_signature_payload_and_truncation_never_install() {
    let lab = Lab::new();
    let good = lab.payload(NEW);
    for index in [
        0,
        package::MAGIC.len(),
        package::HEADER - 1,
        package::HEADER,
        good.len() - 1,
    ] {
        let mut bytes = good.clone();
        bytes[index] ^= 1;
        assert_eq!(lab.stage(&bytes), Err(Error::Signature));
    }
    for n in [0, 32, package::HEADER + 1, good.len() - 1] {
        assert_eq!(lab.stage(&good[..n]), Err(Error::Signature));
    }
    let mut extra = good.clone();
    extra.push(0);
    assert_eq!(lab.stage(&extra), Err(Error::Signature));
    let wrong = Lab::new();
    assert_eq!(lab.stage(&wrong.payload(NEW)), Err(Error::Signature));
    assert!(!lab.root.ready().unwrap());
    lab.assert_content(false);
}

#[test]
fn verified_file_held_and_revalidated_before_install() {
    let lab = Lab::new();
    let pkg = lab.signed();
    let bundle = lab.root.work.join(BUNDLE);
    assert!(fs::write(&bundle, b"replace").is_err());
    drop(pkg);
    fs::write(&bundle, b"replace").unwrap();
    assert!(lab.root.bundle(lab.public()).is_err());
    lab.assert_content(false);
}

#[test]
fn even_signed_bad_members_and_trailing_data_are_rejected() {
    let lab = Lab::new();
    for blob in [lab.make(NEW, true, false), lab.make(NEW, false, true)] {
        lab.stage(&blob).unwrap();
        let mut pkg = lab.root.bundle(lab.public()).unwrap();
        assert_eq!(
            install::transaction(&lab.root, &mut pkg, |_, _| panic!()),
            Err(Error::Signature)
        );
        lab.assert_content(false);
    }
}

#[test]
fn partial_or_cancelled_download_does_not_replace_staged_content() {
    let lab = Lab::new();
    let good = lab.payload(NEW);
    lab.stage(&good).unwrap();
    let cancelled = lab
        .root
        .stage(OLD, NEW, lab.public(), |f| Ok(f.write_all(&good)?), || true);
    assert_eq!(cancelled, Err(Error::Stopped));
    let interrupted = lab.root.stage(
        OLD,
        NEW,
        lab.public(),
        |f| {
            f.write_all(b"partial")?;
            Err(Error::Network)
        },
        || false,
    );
    assert_eq!(interrupted, Err(Error::Network));
    assert!(!lab.root.work.join(INCOMPLETE).exists());
    assert_eq!(fs::read(lab.root.work.join(BUNDLE)).unwrap(), good);
    lab.assert_content(false);
}

#[test]
fn reject_foreign_working_directory_and_preserve_old_recovery_files() {
    let lab = Lab::new();
    let custom = lab.root.work.join("unexpected.dll");
    fs::write(&custom, b"untouched").unwrap();
    assert!(Root::at(&lab.root.base).is_err());
    assert_eq!(fs::read(&custom).unwrap(), b"untouched");
    fs::remove_file(custom).unwrap();
    let mut pkg = lab.signed();
    fs::write(lab.root.backup(0), b"keep").unwrap();
    assert_eq!(
        install::transaction(&lab.root, &mut pkg, |_, _| panic!()),
        Err(Error::Recovery)
    );
    assert_eq!(fs::read(lab.root.backup(0)).unwrap(), b"keep");
    fs::remove_file(lab.root.work.join("owner.ini")).unwrap();
    assert!(Root::at(&lab.root.base).is_err());
    lab.assert_content(false);
}

#[test]
fn incomplete_install_is_not_an_update_target() {
    let lab = Lab::new();
    fs::remove_file(lab.root.file(1)).unwrap();
    assert!(Root::at(&lab.root.base).is_err());
    assert!(Root::at(Path::new("../")).is_err());
}

#[test]
#[ignore = "复核本机签名包，替换隔离的虚构成员，只运行隐藏启动自检"]
fn signed_release_matches_every_packaged_file() {
    let lab = Lab::new();
    let dist = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("dist");
    let version = Version::current();
    let built = dist.join(format!("AirClip-{version}-Desktop-Auto"));
    let bundle = dist.join(format!("AirClip-{version}-Desktop-x64.nku"));
    let mut pkg = Package::verify(
        storage::locked(&bundle).unwrap(),
        &package::public_key().unwrap(),
    )
    .unwrap();
    assert_eq!(pkg.version, version);
    install::transaction(&lab.root, &mut pkg, install::probe).unwrap();
    for name in FILES {
        assert_eq!(
            fs::read(lab.root.base.join(name)).unwrap(),
            fs::read(built.join(name)).unwrap()
        );
    }
}

#[test]
#[ignore = "仅显式联网。用临时安装目录下载公开更新并验签，不运行联网下载的程序"]
fn published_update_matches_local_bundle() {
    let lab = Lab::new();
    let release = github::latest().expect("获取正式发布");
    assert_eq!(release.version, Version::current());
    let same = Root::at(&lab.root.base).unwrap();
    assert_eq!(check(same, false, EPOCH.load(Ordering::Acquire)), Ok(None));
    assert!(!lab.root.work.join(storage::BUNDLE).exists());
    let key = package::public_key().unwrap();
    lab.root
        .stage(
            Version([0, 0, 1]),
            release.version,
            &key,
            |out| github::download(&release, out, || false),
            || false,
        )
        .unwrap();
    let expected = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("dist")
        .join(format!("AirClip-{}-Desktop-x64.nku", release.version));
    let downloaded = fs::read(lab.root.work.join(storage::BUNDLE)).unwrap();
    assert!(downloaded == fs::read(expected).unwrap());
    assert_eq!(lab.root.bundle(&key).unwrap().version, release.version);
    lab.assert_content(false);
}
