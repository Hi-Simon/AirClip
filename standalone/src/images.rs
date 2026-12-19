// SPDX-License-Identifier: GPL-2.0-only
//! 配对后按需准备映像。两个入口使用同一逻辑，缓存位于各自的用户数据目录。
pub(crate) mod https;
use crate::{
    Fault, Result,
    binding::Scope,
    bundle::catalog::{self, Artifact, ImageKind},
    compat::Release,
    ipc,
};
use https::{Failure, Response};
use sha2::{Digest, Sha256, Sha384};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

fn exists(path: &Path, dir: bool) -> Response<bool> {
    match path.symlink_metadata() {
        Ok(m)
            if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
                && (if dir { m.is_dir() } else { m.is_file() }) =>
        {
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        _ => Err(Failure::Disk),
    }
}
fn create(parent: &Path, child: &str) -> Response<PathBuf> {
    if !exists(parent, true)? {
        return Err(Failure::Disk);
    }
    let path = parent.join(child);
    if !exists(&path, true)? {
        fs::create_dir(&path).map_err(|_| Failure::Disk)?;
    }
    if !exists(&path, true)? {
        return Err(Failure::Disk);
    }
    Ok(path)
}
fn matches(path: &Path, artifact: Artifact) -> Response<bool> {
    if !exists(path, false)? {
        return Ok(false);
    }
    let f = File::open(path).map_err(|_| Failure::Disk)?;
    if f.metadata().map_err(|_| Failure::Disk)?.len() != artifact.size as u64 {
        return Ok(false);
    }
    let mut src = f.take(artifact.size as u64 + 1);
    let digest = if artifact.digest.len() == 96 {
        let mut h = Sha384::new();
        io::copy(&mut src, &mut h).map_err(|_| Failure::Disk)?;
        format!("{:X}", h.finalize())
    } else {
        let mut h = Sha256::new();
        io::copy(&mut src, &mut h).map_err(|_| Failure::Disk)?;
        format!("{:X}", h.finalize())
    };
    Ok(digest == artifact.digest)
}
struct Partial(PathBuf);
impl Drop for Partial {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
fn publish(
    directory: &Path,
    file: Artifact,
    mut read: impl FnMut(&mut [u8]) -> Response<usize>,
    allowed: &dyn Fn() -> bool,
) -> Response<()> {
    let final_path = directory.join(file.name);
    let part = directory.join(format!(".{}.part", file.name));
    if !allowed() {
        return Err(Failure::Stopped);
    }
    // 映像的全局互斥锁在建立会话前已持有。异常退出留下的私有临时文件可重建。
    if exists(&part, false)? {
        fs::remove_file(&part).map_err(|_| Failure::Disk)?;
    }
    let output = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&part)
        .map_err(|_| Failure::Disk)?;
    let temp = Partial(part);
    // 发生错误时，先关闭写句柄，再由临时文件守卫清理未通过验证的内容。
    let mut output = output;
    let mut buf = vec![0u8; 64 * 1024];
    let mut remaining = file.size;
    while remaining != 0 {
        if !allowed() {
            return Err(Failure::Stopped);
        }
        let len = remaining.min(buf.len());
        let n = read(&mut buf[..len])?;
        if n == 0 {
            return Err(Failure::Retry);
        }
        if n > len {
            return Err(Failure::Corrupt);
        }
        output.write_all(&buf[..n]).map_err(|_| Failure::Disk)?;
        remaining -= n;
    }
    if read(&mut buf[..1])? != 0 {
        return Err(Failure::Corrupt);
    }
    output.sync_all().map_err(|_| Failure::Disk)?;
    drop(output);
    if !matches(&temp.0, file)? {
        return Err(Failure::Corrupt);
    }
    // 安全软件有时会暂时占用新文件。短暂重试原子替换，不先删除原件。
    for wait in [0, 30, 100, 180] {
        if wait > 0 {
            std::thread::sleep(Duration::from_millis(wait));
        }
        if !allowed() {
            return Err(Failure::Stopped);
        }
        exists(&final_path, false)?;
        match fs::rename(&temp.0, &final_path) {
            Ok(()) => return Ok(()),
            Err(e) if matches!(e.raw_os_error(), Some(5 | 32 | 33)) => (),
            Err(_) => return Err(Failure::Disk),
        }
    }
    Err(Failure::Disk)
}

fn acquire(
    dir: &Path,
    kind: ImageKind,
    artifact: Artifact,
    allowed: &dyn Fn() -> bool,
) -> Response<()> {
    for backup in [false, true] {
        if !allowed() {
            return Err(Failure::Stopped);
        }
        let result = https::Reader::open(kind, artifact, backup)
            .and_then(|s| publish(dir, artifact, |buf| s.read(buf), allowed));
        if backup || result != Err(Failure::Retry) {
            return result;
        }
    }
    Err(Failure::Retry)
}
#[derive(Clone, Copy)]
pub enum Portion {
    Manifest,
    All,
}
fn resolve(
    data: &Path,
    program: &Path,
    kind: ImageKind,
    part: Portion,
    allowed: &dyn Fn() -> bool,
    mut fetch: impl FnMut(&Path, Artifact) -> Response<()>,
) -> Response<PathBuf> {
    let shipped = program.join(kind.shipped());
    let mut list = vec![kind.files()[0]];
    if matches!(part, Portion::All) {
        list.extend_from_slice(&kind.files()[1..]);
        list.push(catalog::ROOT);
    }
    if !allowed() {
        return Err(Failure::Stopped);
    }
    let local = exists(&shipped, true)?;
    if local
        && list
            .iter()
            .all(|file| matches(&shipped.join(file.name), *file) == Ok(true))
    {
        return Ok(shipped);
    }
    let base = create(data, "DeveloperImages")?;
    let store = create(&base, &format!("{}-{}", kind.name(), catalog::BUILD))?;
    for file in list {
        if !allowed() {
            return Err(Failure::Stopped);
        }
        if matches(&store.join(file.name), file)? {
            continue;
        }
        if local && matches(&shipped.join(file.name), file)? {
            let mut reader = File::open(shipped.join(file.name)).map_err(|_| Failure::Disk)?;
            publish(
                &store,
                file,
                |b| reader.read(b).map_err(|_| Failure::Disk),
                allowed,
            )?;
        } else {
            fetch(&store, file)?;
        }
    }
    Ok(store)
}
struct Cancel(Arc<AtomicBool>);
impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}
pub async fn prepare(
    scope: Scope,
    release: Release,
    kind: ImageKind,
    portion: Portion,
) -> Result<PathBuf> {
    let data = crate::DATA.get().ok_or(Fault::NeedsAssets)?;
    let exe = std::env::current_exe().map_err(|_| Fault::NeedsAssets)?;
    let program = exe.parent().ok_or(Fault::NeedsAssets)?.to_owned();
    let cancel = Cancel(Arc::new(AtomicBool::new(false)));
    let stop = Arc::clone(&cancel.0);
    let result = tokio::task::spawn_blocking(move || {
        let start = Instant::now();
        let allowed =
            || !stop.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(255);
        let mut notified = false;
        resolve(data, &program, kind, portion, &allowed, |dir, file| {
            if !allowed()
                || !ipc::authorized()
                || scope.current().is_err()
                || crate::interactive().is_err()
            {
                return Err(Failure::Stopped);
            }
            if !notified {
                ipc::status(
                    &format!("iOS {release} · 正在下载并校验 {} 资源", kind.name()),
                    "neutral",
                    "pause",
                );
                notified = true;
            }
            acquire(dir, kind, file, &allowed)
        })
    })
    .await
    .map_err(|_| Fault::Internal)?;
    drop(cancel);
    result.map_err(|e| match e {
        Failure::Stopped => Fault::Denied,
        Failure::Disk => Fault::NeedsAssets,
        Failure::Corrupt => Fault::AssetMismatch,
        _ => Fault::AssetDownload,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::sync::atomic::AtomicUsize;
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    fn temp() -> PathBuf {
        // 在构建目录做同卷原子替换，以兼容沙箱对系统临时目录的重定向。
        let path = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join(format!(
                "NekoClip-DDI-{}-{}",
                std::process::id(),
                COUNT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir(&path).unwrap();
        path
    }
    #[test]
    fn safe_publish_keeps_old_copy_on_error_and_cancellation() {
        let dir = temp();
        let spec = Artifact {
            name: "test.bin",
            size: 3,
            digest: "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD",
            blob: "",
        };
        let path = dir.join(spec.name);
        fs::write(&path, b"old").unwrap();
        for (bytes, expected) in [
            (&b"ab"[..], Failure::Retry),
            (&b"abd"[..], Failure::Corrupt),
            (&b"abcd"[..], Failure::Corrupt),
        ] {
            let mut reader = Cursor::new(bytes);
            assert_eq!(
                publish(&dir, spec, |x| Ok(reader.read(x).unwrap()), &|| true),
                Err(expected)
            );
            assert_eq!(fs::read(&path).unwrap(), b"old");
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        }
        let mut ok = Cursor::new(b"abc");
        let stop = AtomicBool::new(false);
        assert_eq!(
            publish(
                &dir,
                spec,
                |b| {
                    stop.store(true, Ordering::Relaxed);
                    Ok(ok.read(b).unwrap())
                },
                &|| !stop.load(Ordering::Relaxed)
            ),
            Err(Failure::Stopped)
        );
        assert_eq!(fs::read(&path).unwrap(), b"old");
        ok.set_position(0);
        publish(&dir, spec, |b| Ok(ok.read(b).unwrap()), &|| true).unwrap();
        assert!(matches(&path, spec).unwrap());
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    #[ignore = "离线核对下载的固定资源，需 NC_ASSET_LAB 验收目录，不连接设备"]
    fn verify_routing_and_repair_offline() {
        let source = PathBuf::from(std::env::var_os("NC_ASSET_LAB").unwrap());
        assert!(source.is_absolute() && source.ends_with("NekoClip-asset-test"));
        let data = temp();
        let program = data.join("empty");
        let mut folders = vec![];
        for kind in [ImageKind::Personalized, ImageKind::Cryptex] {
            let source =
                source
                    .join("DeveloperImages")
                    .join(format!("{}-{}", kind.name(), catalog::BUILD));
            let mut requests = vec![];
            let fetch = |dir: &Path, file: Artifact, calls: &mut Vec<&'static str>| {
                calls.push(file.name);
                let mut f = File::open(source.join(file.name)).unwrap();
                publish(
                    dir,
                    file,
                    |buf| f.read(buf).map_err(|_| Failure::Disk),
                    &|| true,
                )
            };
            let dir = resolve(
                &data,
                &program,
                kind,
                Portion::Manifest,
                &|| true,
                |d, f| fetch(d, f, &mut requests),
            )
            .unwrap();
            assert_eq!(requests, ["BuildManifest.plist"]);
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
            assert!(!folders.contains(&dir));
            let all = resolve(&data, &program, kind, Portion::All, &|| true, |d, f| {
                fetch(d, f, &mut requests)
            })
            .unwrap();
            assert_eq!(all, dir);
            assert_eq!(requests.len(), kind.files().len() + 1);
            if kind == ImageKind::Cryptex {
                let images = crate::bundle::assets(&dir).unwrap();
                crate::apple::check_fields(&images).unwrap();
            }
            crate::bundle::root(&dir).unwrap();
            requests.clear();
            fs::write(dir.join("Image.dmg"), b"partial").unwrap();
            fs::write(dir.join(".Image.dmg.part"), b"incomplete").unwrap();
            assert_eq!(
                resolve(
                    &data,
                    &program,
                    kind,
                    Portion::All,
                    &|| false,
                    |_, _| panic!("取消不应取件")
                ),
                Err(Failure::Stopped)
            );
            assert_eq!(fs::read(dir.join("Image.dmg")).unwrap(), b"partial");
            assert_eq!(
                resolve(&data, &program, kind, Portion::All, &|| true, |d, f| fetch(
                    d,
                    f,
                    &mut requests
                ))
                .unwrap(),
                dir
            );
            assert_eq!(requests, ["Image.dmg"]);
            assert_eq!(
                resolve(
                    &data,
                    &program,
                    kind,
                    Portion::All,
                    &|| true,
                    |_, _| panic!("重复请求")
                )
                .unwrap(),
                dir
            );
            assert_eq!(fs::read_dir(&dir).unwrap().count(), kind.files().len() + 1);
            folders.push(dir);
        }
        for (dir, kind) in folders
            .iter()
            .zip([ImageKind::Personalized, ImageKind::Cryptex])
        {
            let present = resolve(&data, &program, kind, Portion::All, &|| true, |_, _| {
                panic!("切换映像后不应重新下载")
            })
            .unwrap();
            assert_eq!(dir, &present);
            // 复现个人离线包布局。用户缓存与程序目录不同，命中时不能尝试联网或创建缓存。
            let shipped = program.join(kind.shipped());
            fs::create_dir_all(&program).unwrap();
            fs::rename(dir, &shipped).unwrap();
            let fresh = data.join("fresh");
            fs::create_dir(&fresh).unwrap();
            for part in [Portion::Manifest, Portion::All] {
                assert_eq!(
                    resolve(&fresh, &program, kind, part, &|| true, |_, _| panic!(
                        "本机包不应联网"
                    ))
                    .unwrap(),
                    shipped
                );
            }
            assert!(fs::read_dir(&fresh).unwrap().next().is_none());
            fs::remove_dir(fresh).unwrap();
            for item in kind.files().iter().chain([&catalog::ROOT]) {
                fs::remove_file(shipped.join(item.name)).unwrap();
            }
            fs::remove_dir(shipped).unwrap();
        }
        fs::remove_dir(program).unwrap();
        fs::remove_dir(data.join("DeveloperImages")).unwrap();
        fs::remove_dir(data).unwrap();
    }
    #[test]
    #[ignore = "仅显式执行，向固定公共站点请求开发资源，绝不连接手机或启动同步"]
    fn live_pinned_assets() {
        let data = PathBuf::from(std::env::var_os("NC_ASSET_LAB").expect("请指定专用资源测试目录"));
        assert!(data.is_absolute() && data.ends_with("NekoClip-asset-test"));
        let program = data.join("empty");
        for kind in [ImageKind::Cryptex, ImageKind::Personalized] {
            let mut calls = 0;
            let path = resolve(
                &data,
                &program,
                kind,
                Portion::All,
                &|| true,
                |dir, file| {
                    calls += 1;
                    std::eprintln!("准备 {} {}", kind.name(), file.name);
                    acquire(dir, kind, file, &|| true)
                },
            )
            .unwrap();
            for spec in kind.files().iter().chain([&catalog::ROOT]) {
                assert!(matches(&path.join(spec.name), *spec).unwrap());
            }
            let reused = resolve(&data, &program, kind, Portion::All, &|| true, |_, _| {
                panic!("缓存重复请求")
            })
            .unwrap();
            assert_eq!(reused, path);
            std::eprintln!("{} 完成，请求 {} 份，复用时没有联网", kind.name(), calls);
        }
    }
}
