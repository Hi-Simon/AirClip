// SPDX-License-Identifier: GPL-2.0-only
//! 使用已认证的 CoreDevice 会话，不新开监听端口。每笔 SET 只接受本次明确声明的索引与 UTI。
use crate::{
    endpoint::{self, Connected},
    pixels::Bytes,
    resource::DATA,
};
use idevice::{
    IdeviceSocket, ReadWrite, RemoteXpcClient, RsdService,
    core_device::{GENERAL_PASTEBOARD as BOARD, PasteboardServiceClient},
    provider::RsdProvider,
    xpc::{Dictionary, XPCMessage, XPCObject as X},
};
use std::time::Duration;
use tokio::time::Instant;
use zeroize::Zeroize;
mod frames;
#[cfg(test)]
mod tests;
use frames::Frames;
const REQUEST: u32 = 0x10000;
const REPLY: u32 = 0x20000;
use crate::body::{CHUNK, Part, Sink, Source, progress};
fn align(n: usize) -> usize {
    (n + 3) & !3
}
fn name(s: &str) -> X {
    X::String(s.to_owned())
}
fn map<const N: usize>(items: [(&str, X); N]) -> X {
    X::Dictionary(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}
fn error(dict: &Dictionary) -> bool {
    ["error", "errorCode", "cferr"].iter().any(|k| {
        dict.get(*k).is_some_and(|v| {
            v.as_bool().copied() != Some(false)
                && v.as_signed_integer() != Some(0)
                && !matches!(v, X::Null)
        })
    }) || ["success", "ok"].iter().any(|k| {
        dict.get(*k)
            .is_some_and(|v| v.as_bool().copied() != Some(true))
    })
}
async fn open(s: &mut Connected) -> Option<IdeviceSocket> {
    let entry = s
        .rsd
        .services
        .get(PasteboardServiceClient::<IdeviceSocket>::rsd_service_name().as_ref())?;
    if !entry.uses_remote_xpc
        || !entry
            .features
            .as_ref()?
            .iter()
            .any(|v| v == "com.apple.coredevice.feature.pasteboard")
    {
        return None;
    }
    s.net.connect_to_service_port(entry.port).await.ok()
}
async fn checked<F: Future<Output = Option<T>>, T>(
    s: &mut Connected,
    live: impl Fn() -> bool,
    task: F,
) -> Option<T> {
    let mut verify = Instant::now() + Duration::from_millis(850);
    tokio::pin!(task);
    loop {
        if !live() {
            return None;
        }
        tokio::select! {
            biased;
            _=tokio::time::sleep_until(verify)=>{
                // 不能取消进行中的 Lockdown 请求并复用半个回复。错误时抛弃本次交付。
                if !live()||s.link.scope.current().is_err()||!endpoint::unlocked(&mut s.lock).await.ok()?{return None}
                verify=Instant::now()+Duration::from_millis(850);
            }
            r=&mut task=>return r.filter(|_|live())
        }
    }
}

impl Sink for Bytes {
    async fn begin(&mut self, len: usize) -> Option<()> {
        if !self.is_empty() || !crate::resource::available(len) {
            return None;
        }
        self.try_reserve_exact(len).ok()
    }
    async fn push(&mut self, chunk: &[u8]) -> Option<()> {
        if self.len() + chunk.len() > self.capacity() {
            return None;
        }
        self.extend_from_slice(chunk);
        Some(())
    }
}
pub async fn download(
    s: &mut Connected,
    index: usize,
    uti: &'static str,
    size: Option<usize>,
    live: impl Fn() -> bool,
    into: &mut impl Sink,
) -> Option<()> {
    if !live() || size.is_some_and(|n| n > DATA) || s.link.scope.current().is_err() {
        return None;
    }
    let io = open(s).await?;
    let resolve = map([
        ("command", name("RESOLVE")),
        ("pasteboardName", name(BOARD)),
        ("itemIndex", X::Int64(index.try_into().ok()?)),
        ("type", name(uti)),
    ]);
    checked(s, &live, async {
        Frames::start(io, resolve)
            .await?
            .receive(size, into, &live)
            .await
    })
    .await
}
pub async fn load(
    s: &mut Connected,
    index: usize,
    uti: &'static str,
    size: Option<usize>,
    live: impl Fn() -> bool,
) -> Option<Bytes> {
    let mut bytes = Bytes::default();
    download(s, index, uti, size, live, &mut bytes).await?;
    Some(bytes)
}

// 所有表示均是借用，只有真正收到匹配的 RESOLVE 后才复制至短暂使用的帧缓冲。
pub struct Memory<'a>(pub Vec<(&'static str, &'a [u8])>);
impl Source for Memory<'_> {
    fn parts(&self) -> Vec<Part> {
        self.0
            .iter()
            .map(|(uti, b)| Part {
                index: 0,
                uti,
                size: b.len(),
            })
            .collect()
    }
    async fn start(&mut self, _: Part) -> Option<()> {
        Some(())
    }
    async fn read(&mut self, p: Part, at: usize, buf: &mut [u8]) -> Option<()> {
        let data = self.0.iter().find(|(uti, _)| *uti == p.uti)?.1;
        buf.copy_from_slice(data.get(at..at + buf.len())?);
        Some(())
    }
}
fn describe(parts: &[Part], source: Option<&impl Source>) -> Option<X> {
    if parts.is_empty() {
        return None;
    }
    let mut items = Vec::new();
    let mut parts = parts.iter().peekable();
    while parts.peek().is_some() {
        let mut types = Vec::new();
        let mut data = Dictionary::new();
        while let Some(p) = parts.next_if(|p| p.index == items.len()) {
            if p.size > DATA || data.contains_key(p.uti) {
                return None;
            }
            types.push(name(p.uti));
            let size = source.map_or(Some(p.size), |s| s.declared(*p));
            let value = match size {
                Some(n) if n <= DATA => map([("size", X::Int64(n as i64))]),
                None => map([]),
                _ => return None,
            };
            data.insert(p.uti.into(), value);
        }
        if types.is_empty() {
            return None;
        }
        items.push(map([
            ("types", X::Array(types)),
            ("data", X::Dictionary(data)),
        ]));
    }
    Some(map([
        ("command", name("SET")),
        ("pasteboardName", name(BOARD)),
        ("items", X::Array(items)),
        ("sourceMetadata", X::Null),
    ]))
}
fn resolve(msg: &XPCMessage, stream: u32, parts: &[Part]) -> Option<usize> {
    let d = msg.message.as_ref()?.as_dictionary()?;
    if stream != 1
        || msg.flags & REQUEST == 0
        || msg.flags & REPLY != 0
        || d.len() != 4
        || d.get("command")?.as_string() != Some("RESOLVE")
        || d.get("pasteboardName")?.as_string() != Some(BOARD)
    {
        return None;
    }
    let idx = usize::try_from(d.get("itemIndex")?.as_signed_integer()?).ok()?;
    let kind = d.get("type")?.as_string()?;
    parts.iter().position(|p| p.index == idx && p.uti == kind)
}
fn header(tag: u64, size: usize) -> Option<Vec<u8>> {
    if size > DATA {
        return None;
    }
    let mut msg = XPCMessage::new(
        None,
        Some(map([
            ("command", name("DATA")),
            ("data", X::Data(Vec::new())),
        ])),
        Some(tag),
    );
    msg.flags = 0x101 | REPLY;
    let mut head = msg.encode(tag).ok()?;
    // 由真实编码器产生字段顺序，防止依赖升级时误覆写其他字节。
    if head.len() != 84
        || head.get(68..76) != Some(b"data\0\0\0\0")
        || head.get(76..80) != Some(&0x8000u32.to_le_bytes())
    {
        return None;
    }
    head[8..16].copy_from_slice(&((60 + align(size)) as u64).to_le_bytes());
    head[36..40].copy_from_slice(&((44 + align(size)) as u32).to_le_bytes());
    head[80..].copy_from_slice(&(size as u32).to_le_bytes());
    Some(head)
}
async fn serve<T: ReadWrite>(
    io: T,
    source: &mut impl Source,
    live: impl Fn() -> bool,
) -> Option<()> {
    let parts = source.parts();
    if !live() {
        return None;
    }
    let mut link = Frames::start(io, describe(&parts, Some(&*source))?).await?;
    let mut done = vec![false; parts.len()];
    // 同一条富文本可能只索取 HTML 或纯文本。文件批次必须每个索引均完成。
    let mut items = vec![false; parts.last()?.index + 1];
    let mut tags = std::collections::HashSet::new();
    let mut ack = false;
    let mut scratch = Bytes::default();
    while !ack || done.contains(&false) {
        if !live() {
            return None;
        }
        let sufficient = ack && items.iter().all(|v| *v);
        // 只有确认和每项至少一种表示均已到达时，才允许结束可选格式等待。
        // 未打开正文的空确认或缺少文件都不能记为交付。
        let idle = if sufficient {
            Duration::from_millis(750)
        } else {
            Duration::from_secs(8)
        };
        let (channel, msg) = match tokio::time::timeout(idle, link.control()).await {
            Ok(None) if sufficient && link.finished() => break,
            Ok(result) => result?,
            Err(_) if sufficient && link.between_messages() => break,
            Err(_) => return None,
        };
        let d = msg.message.as_ref()?.as_dictionary()?;
        if !live() || error(d) {
            return None;
        }
        match d.get("command")?.as_string()? {
            "SET_REPLY"
                if !ack
                    && channel == 3
                    && msg.message_id == Some(1)
                    && (msg.flags & (REPLY | REQUEST)) == REPLY =>
            {
                ack = true
            }
            "RESOLVE" => {
                let i = resolve(&msg, channel, &parts)?;
                let tag = msg.message_id?;
                if done[i] || !tags.insert(tag) {
                    return None;
                }
                let p = parts[i];
                source.start(p).await?;
                let length = source.length(p)?;
                if source.declared(p).is_some_and(|s| s != length) {
                    return None;
                }
                let head = header(tag, length)?;
                if length == 0 {
                    source.finish(p).await?
                }
                // WIC 或富格式重建可能跨过锁屏检查期限，让外层先处理到期的会话核验。
                tokio::task::yield_now().await;
                if !live() {
                    return None;
                }
                link.write(3, &head).await?;
                let mut at = 0;
                while at < length {
                    if !live() {
                        return None;
                    }
                    let n = CHUNK.min(length - at);
                    scratch.resize(n, 0);
                    source.read(p, at, &mut scratch).await?;
                    if !live() {
                        return None;
                    }
                    // 保留最后一块，源校验成功后才发完这个 DATA。
                    if at + n == length {
                        source.finish(p).await?;
                    }
                    if !live() {
                        return None;
                    }
                    link.write(3, &scratch).await?;
                    scratch.as_mut_slice().zeroize();
                    at += n;
                }
                link.write(3, &[0; 3][..align(length) - length]).await?;
                done[i] = true;
                items[p.index] = true;
            }
            _ => return None,
        }
    }
    live().then_some(())
}
pub async fn provide(
    s: &mut Connected,
    source: &mut impl Source,
    live: impl Fn() -> bool,
) -> Option<()> {
    if !live() || s.link.scope.current().is_err() {
        return None;
    }
    let io = open(s).await?;
    if !live() || !endpoint::unlocked(&mut s.lock).await.ok()? {
        return None;
    }
    checked(s, &live, serve(io, source, &live)).await
}
