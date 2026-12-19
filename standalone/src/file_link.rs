// SPDX-License-Identifier: GPL-2.0-only
//! 每次新复制至多一条本机连接，保留连接即保留可撤销的提供权。
//! 客户端只向同用户、同会话的管道发送数据。辅助程序另行校验插件的 SID、进程、路径与 SHA-256。
use crate::{
    body::{CHUNK, Part, Sink, Source},
    document::{self, Batch, File},
    resource::DATA,
};
use sha2::{Digest, Sha256};
use std::{
    fs::OpenOptions,
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, IntoRawHandle},
    },
    ptr::null_mut,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::windows::named_pipe::NamedPipeClient,
    time::{Instant, timeout},
};
use windows_sys::Win32::{
    Foundation::{GENERIC_READ, HANDLE, LocalFree},
    Security::{
        Authorization::{GetSecurityInfo, SE_KERNEL_OBJECT},
        EqualSid, GetTokenInformation, OWNER_SECURITY_INFORMATION, TOKEN_USER, TokenUser,
    },
    Storage::FileSystem::{
        FILE_FLAG_OVERLAPPED, FILE_WRITE_DATA, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
        SYNCHRONIZE,
    },
    System::{
        Pipes::{GetNamedPipeServerProcessId, GetNamedPipeServerSessionId},
        RemoteDesktop::ProcessIdToSessionId,
    },
};

const CONNECT: Duration = Duration::from_millis(1600);
// 最后一个文件资格释放本进程的 OLE 线程。外部助手由自身管理。
struct LocalFiles(Option<fn()>);
impl Drop for LocalFiles {
    fn drop(&mut self) {
        if let Some(stop) = self.0.take() {
            stop()
        }
    }
}
pub struct Ticket {
    // 字段按声明顺序释放。先断开管道，避免 OLE 线程仍在等待读取。
    pipe: NamedPipeClient,
    _local: LocalFiles,
    server: u32,
    marker: u32,
    pub batch: Batch,
    index: Option<usize>,
    incoming: Option<(usize, Sha256)>,
}
fn user_owns(pipe: HANDLE) -> bool {
    // SAFETY: TOKEN_USER 及变长 SID 同时存放于按指针对齐的栈缓冲区，
    // 管道的安全描述符由 GetSecurityInfo 分配，只在 EqualSid 返回后释放。
    unsafe {
        let mut token = [0usize; 64];
        let mut returned = 0;
        if GetTokenInformation(
            -4isize as HANDLE,
            TokenUser,
            token.as_mut_ptr().cast(),
            std::mem::size_of_val(&token) as u32,
            &mut returned,
        ) == 0
        {
            return false;
        }
        let (mut owner, mut sd) = (null_mut(), null_mut());
        if GetSecurityInfo(
            pipe,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut sd,
        ) != 0
        {
            return false;
        }
        let local = (*token.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        let ok = !owner.is_null() && EqualSid(local, owner) != 0;
        LocalFree(sd);
        ok
    }
}
pub(crate) async fn connect(local: bool) -> Option<(NamedPipeClient, u32)> {
    let me = std::process::id();
    let mut session = 0;
    if unsafe { ProcessIdToSessionId(me, &mut session) } == 0 || session == 0 {
        return None;
    }
    let mut path = format!(r"\\.\pipe\NekoClip.Files.2.{session}.{me}");
    let mut legacy = true;
    let until = Instant::now() + Duration::from_millis(440);
    let f = loop {
        match OpenOptions::new()
            // 不请求 GENERIC_WRITE 中的 FILE_CREATE_PIPE_INSTANCE。
            .access_mode(GENERIC_READ | FILE_WRITE_DATA | SYNCHRONIZE)
            .custom_flags(FILE_FLAG_OVERLAPPED)
            .security_qos_flags(SECURITY_IDENTIFICATION | SECURITY_SQOS_PRESENT)
            .open(&path)
        {
            Ok(file) => break file,
            // 仅在上一条连接尚未释放的短窗口等待，不轮询缺席的助手。
            Err(e) if e.raw_os_error() == Some(231) && Instant::now() < until => {
                tokio::time::sleep(Duration::from_millis(12)).await
            }
            // 登录唤醒器只接受固定版本、同用户和同会话的插件。连接本身不读取剪贴板。
            Err(e) if !local && legacy && e.kind() == std::io::ErrorKind::NotFound => {
                legacy = false;
                path = format!(
                    r"\\.\pipe\NekoClip.Files.Wake.{}.{session}",
                    // 唤醒管道属于冻结的插件适配器，独立版升级不改变其名称。
                    "0.9.5"
                );
            }
            Err(_) => return None,
        }
    };
    let h = f.as_raw_handle();
    let (mut pid, mut peer) = (0, 0);
    if !user_owns(h)
        || unsafe { GetNamedPipeServerSessionId(h, &mut peer) } == 0
        || session != peer
        || unsafe { GetNamedPipeServerProcessId(h, &mut pid) } == 0
        || pid == 0
        || (pid == me) != local
    {
        return None;
    }
    // SAFETY: 已验证本机管道和进程，FILE_FLAG_OVERLAPPED 已设置，句柄所有权仅移交一次。
    let pipe = unsafe { NamedPipeClient::from_raw_handle(f.into_raw_handle()) }.ok()?;
    Some((pipe, pid))
}
fn hello(seq: u32, batch: &Batch) -> Option<Vec<u8>> {
    let count = u32::try_from(batch.files.len()).ok()?;
    if seq == 0 || count == 0 || batch.files.len() > document::MAX_ITEMS || batch.revision < 0 {
        return None;
    }
    let mut v = Vec::new();
    v.try_reserve_exact(12 + batch.files.len().checked_mul(8)?)
        .ok()?;
    v.extend_from_slice(b"NCP2");
    v.extend_from_slice(&seq.to_le_bytes());
    v.extend_from_slice(&count.to_le_bytes());
    for f in &batch.files {
        if !f.valid() {
            return None;
        }
        v.extend_from_slice(&f.kind.to_le_bytes());
        v.extend_from_slice(&(f.size.map(|n| n as u32).unwrap_or(u32::MAX)).to_le_bytes());
    }
    Some(v)
}
fn start() -> Option<LocalFiles> {
    if let Some(host) = crate::ipc::local() {
        if !(host.start_files)() {
            return None;
        }
        Some(LocalFiles(Some(host.stop_files)))
    } else {
        Some(LocalFiles(None))
    }
}
pub async fn available() -> bool {
    // 独立版延迟到第一份文件才创建 OLE 工作线程。
    if crate::ipc::local().is_some() {
        return true;
    }
    probe(false).await
}
// 仅验证就绪和身份。禁止读取或更改系统剪贴板。
pub(crate) async fn probe(local: bool) -> bool {
    let Some((mut pipe, _)) = connect(local).await else {
        return false;
    };
    timeout(CONNECT, async {
        if pipe.write_all(b"NCT2\0\0\0\0\0\0\0\0").await.is_err() {
            return false;
        }
        matches!(pipe.read_u8().await, Ok(b'P')) && pipe.write_all(b"K").await.is_ok()
    })
    .await
    .unwrap_or(false)
}
impl Ticket {
    pub async fn offer(
        doc: impl Into<Batch>,
        seq: u32,
        allowed: impl Fn() -> bool,
    ) -> Option<Self> {
        if !allowed() {
            return None;
        }
        let batch = doc.into();
        let msg = hello(seq, &batch)?;
        let local = start()?;
        let (mut pipe, server) = connect(crate::ipc::local().is_some()).await?;
        let marker = crate::win::file_marker();
        if marker == 0 || !allowed() || crate::win::version() != seq {
            return None;
        }
        timeout(CONNECT, async {
            pipe.write_all(&msg).await.ok()?;
            if pipe.read_u8().await.ok()? != b'A'
                || !crate::win::owns_file(server, marker)
                || !allowed()
            {
                return None;
            }
            Some(Self {
                pipe,
                _local: local,
                server,
                marker,
                batch,
                index: None,
                incoming: None,
            })
        })
        .await
        .ok()
        .flatten()
    }
    pub fn live(&self) -> bool {
        crate::win::owns_file(self.server, self.marker)
    }
    // read_u8 只读单字节。select! 被手机通知或本机事件打断后可以从同一位置继续。
    pub async fn requested(slot: &mut Option<Self>) -> bool {
        let Some(t) = slot.as_mut() else {
            return std::future::pending().await;
        };
        matches!(t.pipe.read_u8().await, Ok(b'F')) && t.live()
    }
    pub async fn request_index(&mut self) -> Option<usize> {
        let id = timeout(CONNECT, self.pipe.read_u32_le()).await.ok()?.ok()? as usize;
        if id >= self.batch.files.len() || !self.live() {
            return None;
        }
        self.index = Some(id);
        Some(id)
    }
    pub async fn commit(&mut self, allowed: impl Fn() -> bool) -> bool {
        let Some((0, digest)) = self.incoming.take() else {
            return false;
        };
        self.index = None;
        if !allowed() || !self.live() || self.pipe.write_all(&digest.finalize()).await.is_err() {
            return false;
        }
        if !matches!(
            timeout(Duration::from_secs(4), self.pipe.read_u8()).await,
            Ok(Ok(b'V'))
        ) {
            return false;
        }
        allowed() && self.live()
    }
    // 新的手机内容到达时先撤旧项。只认辅助程序在持有剪贴板锁时返回的清空序号。
    pub async fn retire(mut self) -> Option<u32> {
        timeout(Duration::from_millis(500), async {
            if !self.live() {
                return None;
            }
            self.pipe.write_all(b"X").await.ok()?;
            if self.pipe.read_u8().await.ok()? != b'R' {
                return None;
            }
            let version = self.pipe.read_u32_le().await.ok().filter(|n| *n != 0)?;
            self.pipe.write_all(b"K").await.ok()?;
            Some(version)
        })
        .await
        .ok()
        .flatten()
    }
}
impl Sink for Ticket {
    async fn begin(&mut self, len: usize) -> Option<()> {
        let file = self.batch.files.get(self.index?)?;
        if self.incoming.is_some()
            || len > DATA
            || file.size.is_some_and(|n| n != len)
            || !self.live()
        {
            return None;
        }
        let mut h = *b"DAT2\0\0\0\0";
        h[4..].copy_from_slice(&(len as u32).to_le_bytes());
        self.pipe.write_all(&h).await.ok()?;
        self.incoming = Some((len, Sha256::new()));
        Some(())
    }
    async fn push(&mut self, bytes: &[u8]) -> Option<()> {
        if !self.live() {
            return None;
        }
        let (left, hash) = self.incoming.as_mut()?;
        *left = left.checked_sub(bytes.len())?;
        for block in bytes.chunks(CHUNK) {
            self.pipe.write_all(block).await.ok()?;
            hash.update(block);
            crate::body::progress()
        }
        Some(())
    }
}
// 反方向仅携带剪贴板序号和类型索引。管道不能指定路径，助手独立验证系统剪贴板和被选中文件。
pub struct Copied {
    pipe: NamedPipeClient,
    _local: LocalFiles,
    pub entries: Vec<Part>,
    seq: u32,
    active: Option<(Part, usize, Sha256)>,
}
impl Copied {
    pub async fn open(seq: u32, live: impl Fn() -> bool) -> Option<Self> {
        if seq == 0 || !live() || seq != crate::win::version() {
            return None;
        }
        let local = start()?;
        let (mut pipe, _) = connect(crate::ipc::local().is_some()).await?;
        timeout(Duration::from_secs(9), async {
            let mut h = *b"NCS2\0\0\0\0\0\0\0\0";
            h[4..8].copy_from_slice(&seq.to_le_bytes());
            if !live() || seq != crate::win::version() {
                return None;
            }
            pipe.write_all(&h).await.ok()?;
            if pipe.read_u8().await.ok()? != b'S' {
                return None;
            }
            let count = pipe.read_u32_le().await.ok()? as usize;
            if count == 0 || count > crate::document::MAX_ITEMS {
                return None;
            }
            let mut entries = Vec::new();
            entries.try_reserve_exact(count).ok()?;
            for index in 0..count {
                let kind = pipe.read_u32_le().await.ok()?;
                let size = pipe.read_u32_le().await.ok()? as usize;
                let file = File {
                    kind,
                    size: Some(size),
                };
                if !file.valid() {
                    return None;
                }
                entries.push(Part {
                    index,
                    uti: file.uti()?,
                    size,
                })
            }
            if !live() || seq != crate::win::version() {
                return None;
            }
            Some(Self {
                pipe,
                _local: local,
                entries,
                seq,
                active: None,
            })
        })
        .await
        .ok()?
    }
}
impl Source for Copied {
    fn parts(&self) -> Vec<Part> {
        self.entries.clone()
    }
    async fn start(&mut self, p: Part) -> Option<()> {
        if self.active.is_some()
            || self.entries.get(p.index) != Some(&p)
            || self.seq != crate::win::version()
        {
            return None;
        }
        let mut r = *b"F\0\0\0\0";
        r[1..].copy_from_slice(&(p.index as u32).to_le_bytes());
        self.pipe.write_all(&r).await.ok()?;
        if self.pipe.read_u8().await.ok()? != b'D' {
            return None;
        }
        self.active = Some((p, 0, Sha256::new()));
        Some(())
    }
    async fn read(&mut self, p: Part, at: usize, buf: &mut [u8]) -> Option<()> {
        if self.seq != crate::win::version() {
            return None;
        }
        let (key, pos, hash) = self.active.as_mut()?;
        if *key != p || *pos != at || at.checked_add(buf.len())? > p.size {
            return None;
        }
        self.pipe.read_exact(buf).await.ok()?;
        hash.update(&*buf);
        *pos += buf.len();
        Some(())
    }
    async fn finish(&mut self, p: Part) -> Option<()> {
        let (key, n, hash) = self.active.take()?;
        if key != p || n != p.size {
            return None;
        }
        let mut digest = [0; 32];
        self.pipe.read_exact(&mut digest).await.ok()?;
        if digest != <[u8; 32]>::from(hash.finalize()) || self.seq != crate::win::version() {
            return None;
        }
        self.pipe.write_all(b"V").await.ok()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_typed_metadata() {
        let doc = Batch::from(crate::document::Pdf {
            revision: 1,
            size: None,
            notes: true,
        });
        let greeting = hello(11, &doc).unwrap();
        assert_eq!(
            &greeting,
            b"NCP2\x0b\0\0\0\x01\0\0\0\x01\0\0\0\xff\xff\xff\xff"
        );
        assert!(hello(0, &doc).is_none());
        for pair in [
            (0, Some(17)),
            (1, Some(0)),
            (1, Some(DATA + 1)),
            (u32::MAX, None),
        ] {
            let mut invalid = doc.clone();
            invalid.files[0] = File {
                kind: pair.0,
                size: pair.1,
            };
            assert!(hello(1, &invalid).is_none())
        }
    }
}
