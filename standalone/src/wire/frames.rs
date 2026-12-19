// SPDX-License-Identifier: GPL-2.0-only
//! 一个短连接只做一笔事务。由 idevice 握手，独立维护双通道的窗口与消息边界。
//! 出站大内容不会经过 XPCObject::Data 的多层 Vec 克隆。
use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
const WINDOW: i64 = 65535;
const FRAME: usize = 16384;
const GRANT: usize = 256 * 1024;
const CONTROL: usize = 65536;

pub(super) struct Frames<T> {
    io: T,
    send: [i64; 3], // 连接、根通道、应答通道
    initial: i64,
    credit: [usize; 2],
    pending: [Bytes; 2],
    between_frames: bool,
    eof: bool,
}
impl<T: ReadWrite> Frames<T> {
    pub async fn start(mut io: T, object: X) -> Option<Self> {
        {
            let mut client = RemoteXpcClient::new(&mut io).await.ok()?;
            client.do_handshake().await.ok()?;
        }
        // 固定版本握手的三个 DATA 为 44 字节空字典、两个 24 字节空信封。
        let mut f = Self {
            io,
            send: [WINDOW - 92, WINDOW - 68, WINDOW - 24],
            initial: WINDOW,
            credit: [0; 2],
            pending: Default::default(),
            between_frames: true,
            eof: false,
        };
        let mut msg = XPCMessage::new(None, Some(object), Some(1));
        msg.flags = 0x101 | REQUEST;
        let data = Bytes::new(msg.encode(1).ok()?);
        f.write(1, &data).await?;
        Some(f)
    }
    async fn frame(&mut self, k: u8, flags: u8, id: u32, data: &[u8]) -> Option<()> {
        if data.len() > FRAME {
            return None;
        }
        let mut h = [0u8; 9];
        h[..3].copy_from_slice(&(data.len() as u32).to_be_bytes()[1..]);
        h[3] = k;
        h[4] = flags;
        h[5..].copy_from_slice(&id.to_be_bytes());
        self.io.write_all(&h).await.ok()?;
        self.io.write_all(data).await.ok()?;
        self.io.flush().await.ok()
    }
    // 只有在完整帧边界且没有残留消息时才可结束可选表示等待。
    pub fn between_messages(&self) -> bool {
        self.between_frames && self.pending.iter().all(|b| b.is_empty())
    }
    pub fn finished(&self) -> bool {
        self.eof && self.between_messages()
    }
    async fn next(&mut self) -> Option<()> {
        let mut header = [0; 9];
        let n = self.io.read(&mut header).await.ok()?;
        if n == 0 {
            self.eof = true;
            return None;
        }
        self.between_frames = false;
        if n < header.len() {
            self.io.read_exact(&mut header[n..]).await.ok()?;
        }
        let [a, b, c, k, flags, ..] = header;
        let length = u32::from_be_bytes([0, a, b, c]) as usize;
        let id = u32::from_be_bytes(header[5..].try_into().ok()?) & 0x7fffffff;
        if length > FRAME {
            return None;
        }
        let mut chunk = Bytes::new(vec![0; length]);
        self.io.read_exact(&mut chunk).await.ok()?;
        match (k, id) {
            (0, 1 | 3) if flags & 8 == 0 => {
                let ix = (id / 2) as usize;
                let p = &mut self.pending[ix];
                if p.len() + length > CONTROL + FRAME {
                    return None;
                }
                if p.is_empty() {
                    *p = chunk
                } else {
                    p.extend_from_slice(&chunk)
                }
                self.credit[ix] += length;
                if self.credit[ix] >= GRANT {
                    let n = std::mem::take(&mut self.credit[ix]) as u32;
                    for ch in [0, id] {
                        self.frame(8, 0, ch, &n.to_be_bytes()).await?
                    }
                }
            }
            (4, 0) if flags & 1 == 0 && length.is_multiple_of(6) => {
                for kv in chunk.as_chunks::<6>().0 {
                    if kv[..2] == [0, 4] {
                        let size = u32::from_be_bytes(kv[2..].try_into().ok()?) as i64;
                        if size > i32::MAX as i64 {
                            return None;
                        }
                        for n in &mut self.send[1..] {
                            *n += size - self.initial;
                        }
                        self.initial = size;
                    }
                }
                self.frame(4, 1, 0, &[]).await?;
            }
            (4, 0) if flags & 1 != 0 && length == 0 => (),
            (6, 0) if length == 8 => {
                if flags & 1 == 0 {
                    self.frame(6, 1, 0, &chunk).await?
                }
            }
            (8, 0 | 1 | 3) if length == 4 => {
                let i = match id {
                    0 => 0,
                    1 => 1,
                    _ => 2,
                };
                let n = u32::from_be_bytes(chunk[..].try_into().ok()?) & 0x7fffffff;
                self.send[i] += i64::from(n);
                if n == 0 || self.send[i] > i32::MAX as i64 {
                    return None;
                }
            }
            (1 | 2 | 9, 1 | 3) => (), // HEADERS、PRIORITY、CONTINUATION
            _ => return None,
        }
        self.between_frames = true;
        Some(())
    }
    pub async fn write(&mut self, id: u32, mut buf: &[u8]) -> Option<()> {
        let i = if id == 1 { 1 } else { 2 };
        while !buf.is_empty() {
            let credit = self.send[i].min(self.send[0]);
            if credit <= 0 {
                self.next().await?;
                continue;
            }
            let count = buf.len().min(FRAME).min(credit as usize);
            self.frame(0, 0, id, &buf[..count]).await?;
            self.send[i] -= count as i64;
            self.send[0] -= count as i64;
            buf = &buf[count..];
            progress()
        }
        Some(())
    }
    async fn require(&mut self, index: usize, n: usize) -> Option<()> {
        if n > CONTROL {
            return None;
        }
        while self.pending[index].len() < n {
            self.next().await?
        }
        Some(())
    }
    // 握手回复和业务回复均可能分片或合并。控制区只接受小型、扁平的应答。
    pub async fn control(&mut self) -> Option<(u32, XPCMessage)> {
        loop {
            // 流控等待时可能同时读到了拒绝和下一项的请求。优先解析手机应答。
            for (i, buf) in self.pending.iter_mut().enumerate().rev() {
                if buf.len() < 24 {
                    continue;
                }
                let n = body_len(buf)?;
                if n > CONTROL - 24 {
                    return None;
                }
                if buf.len() < 24 + n {
                    continue;
                }
                let msg = flat(&buf[..24 + n])?;
                buf.drain(..24 + n);
                if populated(&msg) {
                    return Some((1 + i as u32 * 2, msg));
                }
            }
            if self.pending.iter().any(|b| b.len() >= 24) {
                // 若同一帧合并了多条，先清空已完整的一条。
                let mut ready = false;
                for b in &self.pending {
                    if b.len() >= 24 && body_len(b)? + 24 <= b.len() {
                        ready = true
                    }
                }
                if ready {
                    continue;
                }
            }
            self.next().await?;
        }
    }
    // 数据可能先于 command 字段到达。先交给未提交的接收器，完整控制字段和哈希核对后才能发布。
    pub async fn receive(
        &mut self,
        expected: Option<usize>,
        sink: &mut impl Sink,
        live: impl Fn() -> bool,
    ) -> Option<()> {
        let mut prefix = Bytes::default();
        let (len, body, count) = loop {
            if !live() {
                return None;
            }
            self.require(1, 24).await?;
            let n = body_len(&self.pending[1])?;
            if n == 0 {
                self.pending[1].drain(..24);
                continue;
            }
            if n < 20 {
                return None;
            }
            self.require(1, 44).await?;
            let b = &self.pending[1];
            let fields = dict_count(b, n)?;
            if fields == 0 {
                if n != 20 {
                    return None;
                }
                self.pending[1].drain(..44);
                continue;
            }
            // 探测每个顶层字段的真实边界，不在二进制流内搜索命令或魔数。
            let mut offset = 44;
            let mut found = None;
            for _ in 0..fields {
                self.require(1, offset + 4).await?;
                let start = offset;
                while !self.pending[1][offset..offset + 4].contains(&0) {
                    offset += 4;
                    self.require(1, offset + 4).await?;
                }
                offset += 4;
                self.require(1, offset + 8).await?;
                let b = &self.pending[1];
                if b.get(start..start + 5) == Some(b"data\0") && word(b, offset)? == 0x8000 {
                    let size = word(b, offset + 4)? as usize;
                    if size > DATA
                        || expected.is_some_and(|e| e != size)
                        || offset + 8 + align(size) > n + 24
                    {
                        return None;
                    }
                    found = Some((size, offset + 8));
                    break;
                }
                offset = field_end(b, offset)?;
                if offset > n + 24 {
                    return None;
                }
            }
            let (size, end) = found?;
            let reduced = n.checked_sub(align(size))?;
            if reduced + 24 > CONTROL {
                return None;
            }
            prefix.extend(self.pending[1].drain(..end));
            prefix[end - 4..].fill(0);
            break (size, reduced, end);
        };
        if !live() {
            return None;
        }
        sink.begin(len).await?;
        let mut remaining = len;
        while remaining > 0 {
            if !live() {
                return None;
            }
            self.require(1, 1).await?;
            let buffer = &mut self.pending[1];
            let n = remaining.min(buffer.len());
            sink.push(&buffer[..n]).await?;
            buffer[..n].zeroize();
            buffer.drain(..n);
            remaining -= n;
            progress();
        }
        let pad = align(len) - len;
        let rest = 24 + body - count;
        self.require(1, rest + pad).await?;
        self.pending[1].drain(..pad);
        prefix.extend(self.pending[1].drain(..rest));
        prefix[8..16].copy_from_slice(&(body as u64).to_le_bytes());
        prefix[36..40].copy_from_slice(&((body - 16) as u32).to_le_bytes());
        let dict = flat(&prefix)?.message?.to_dictionary()?;
        (live()
            && dict.get("command")?.as_string() == Some("DATA")
            && !error(&dict)
            && matches!(dict.get("data"),Some(X::Data(d)) if d.is_empty()))
        .then_some(())
    }
}
fn populated(msg: &XPCMessage) -> bool {
    msg.message
        .as_ref()
        .and_then(X::as_dictionary)
        .is_some_and(|v| !v.is_empty())
}
fn word(b: &[u8], p: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(p..p + 4)?.try_into().ok()?))
}
fn body_len(b: &[u8]) -> Option<usize> {
    if word(b, 0)? != 0x29b00b92 {
        return None;
    }
    let n = u64::from_le_bytes(b.get(8..16)?.try_into().ok()?);
    (n <= u32::MAX as u64 + 16 && n % 4 == 0).then_some(n as usize)
}
fn dict_count(b: &[u8], n: usize) -> Option<u32> {
    if n < 20
        || word(b, 24)? != 0x42133742
        || word(b, 28)? != 5
        || word(b, 32)? != 0xf000
        || word(b, 36)? as usize != n - 16
    {
        return None;
    }
    word(b, 40)
}
fn field_end(b: &[u8], start: usize) -> Option<usize> {
    Some(
        start
            + match word(b, start)? {
                0x1000 => 4,
                0x2000 => 8,
                0x3000 | 0x4000 | 0x5000 | 0x7000 => 12,
                0x8000 | 0x9000 => 8 + align(word(b, start + 4)? as usize),
                0xa000 => 20,
                _ => return None,
            },
    )
}
fn flat(b: &[u8]) -> Option<XPCMessage> {
    let n = body_len(b)?;
    if n + 24 != b.len() {
        return None;
    }
    if n > 0 {
        let count = dict_count(b, n)?;
        let mut at = 44;
        let mut fields = std::collections::HashSet::new();
        for _ in 0..count {
            let end = at + b.get(at..)?.iter().position(|c| *c == 0)?;
            if !fields.insert(&b[at..end]) {
                return None;
            }
            at = field_end(b, align(end + 1))?;
            if at > b.len() {
                return None;
            }
        }
        if at != b.len() {
            return None;
        }
    }
    XPCMessage::decode(b).ok()
}
