// SPDX-License-Identifier: GPL-2.0-only
//! 映像上传只统计流量。剪贴板握手只接收控制帧，不发起任何数据请求。
use super::Check;
use idevice::{
    IdeviceSocket, RemoteXpcClient,
    cryptexd::{CLIENT_VERSION, CryptexInstallRequest},
    xpc::{Dictionary, XPCObject as X},
};
use std::{
    io,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    },
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf},
    time::{Instant, sleep},
};

// 数字只表示写入本地通道的进度。服务确认仍由原有应答或独立状态核对决定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UploadStage {
    Writing(usize),
    Confirming,
}

#[derive(Debug, Default)]
pub(crate) struct Upload {
    offset: AtomicUsize,
    sent: AtomicBool,
}

impl Upload {
    pub(crate) fn written(&self, offset: usize) {
        self.offset.fetch_max(offset, Relaxed);
    }

    pub(crate) fn submitted(&self) {
        self.sent.store(true, Relaxed);
    }

    fn stage(&self) -> UploadStage {
        if self.sent.load(Relaxed) {
            UploadStage::Confirming
        } else {
            UploadStage::Writing(self.offset.load(Relaxed))
        }
    }

    // 只在一次临时映像传输期间运行，慢速连接可继续。零进展、无确认和持续传输均有上限。
    pub(crate) async fn supervise(
        &self,
        request: impl Future<Output = Check<()>>,
        mut notify: impl FnMut(UploadStage),
    ) -> Check<()> {
        let mut request = std::pin::pin!(request);
        let mut previous = self.stage();
        let mut changed = Instant::now();
        loop {
            tokio::select! {
                biased;
                result = &mut request => return result,
                _ = sleep(Duration::from_secs(3)) => {
                    let current = self.stage();
                    if current != previous {
                        previous = current;
                        changed = Instant::now();
                        notify(current);
                    } else if changed.elapsed() >= Duration::from_secs(75) {
                        return Err("映像通道持续无进展，开始复查手机");
                    }
                }
            }
        }
    }
}

#[derive(Debug, Default)]
struct Stats {
    upload: Upload,
    tx: AtomicUsize,
    rx: AtomicUsize,
    ends: AtomicUsize,
    accepted: AtomicUsize,
    reply: AtomicUsize,
    settings: AtomicUsize,
}

// 统计映像服务连接的 HTTP/2 控制帧。只保留 9 字节头，不复制载荷。
#[derive(Debug, Default)]
struct Counts {
    head: [u8; 9],
    used: usize,
    skip: usize,
}
impl Counts {
    fn update(&mut self, mut bytes: &[u8], stats: &Stats) {
        while !bytes.is_empty() {
            if self.skip > 0 {
                let n = self.skip.min(bytes.len());
                bytes = &bytes[n..];
                self.skip -= n;
                continue;
            }
            let n = (9 - self.used).min(bytes.len());
            self.head[self.used..self.used + n].copy_from_slice(&bytes[..n]);
            self.used += n;
            bytes = &bytes[n..];
            if self.used != 9 {
                continue;
            }
            let h = self.head;
            let stream = u32::from_be_bytes([h[5] & 0x7f, h[6], h[7], h[8]]);
            self.skip = u32::from_be_bytes([0, h[0], h[1], h[2]]) as usize;
            self.used = 0;
            if h[3] == 4 && stream == 0 {
                stats.settings.fetch_add(1, Relaxed);
            }
            if h[3] == 0 && self.skip > 0 {
                if matches!(stream, 1 | 3) {
                    stats.reply.fetch_add(1, Relaxed);
                } else if (5..=13).contains(&stream) && stream % 2 == 1 {
                    stats.accepted.fetch_or(1 << ((stream - 5) / 2), Relaxed);
                }
            }
        }
    }
}

#[derive(Debug)]
struct Meter {
    socket: IdeviceSocket,
    stats: Arc<Stats>,
    counts: Counts,
}

impl AsyncRead for Meter {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        dst: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let start = dst.filled().len();
        let result = Pin::new(&mut self.socket).poll_read(cx, dst);
        if result.is_ready() {
            self.stats.rx.fetch_add(dst.filled().len() - start, Relaxed);
            let meter = &mut *self;
            meter.counts.update(&dst.filled()[start..], &meter.stats);
        }
        result
    }
}
impl AsyncWrite for Meter {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.socket).poll_write(cx, data);
        if let Poll::Ready(Ok(n)) = result {
            let before = self.stats.tx.fetch_add(n, Relaxed);
            // 只计实际大块写入，HTTP/2 保活和窗口应答不能让停滞的上传一直续期。
            if n >= 1024 {
                self.stats.upload.written(before + n);
            }
            if (before + n) / (2 << 20) != before / (2 << 20) {
                println!("映像通道本地累计写入 {} KiB", (before + n) / 1024);
            }
            // 当前库将每项文件结束单独编码为空 DATA/END_STREAM 帧。此统计不参与结果判定。
            if n == 9 && data.len() == 9 && data[..5] == [0, 0, 0, 0, 1] {
                let count = self.stats.ends.fetch_add(1, Relaxed) + 1;
                println!("已送入本地通道的文件结束帧 {count}/5");
            }
        }
        result
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_shutdown(cx)
    }
}

fn reply(value: plist::Value) -> Check<()> {
    let d = value.as_dictionary().ok_or("开发服务响应类型不符")?;
    if let Some(reason) = d.get("cferr") {
        if let Some(code) = reason
            .as_dictionary()
            .and_then(|p| p.get("cferr_code"))
            .and_then(plist::Value::as_signed_integer)
        {
            println!("映像服务返回系统错误代码 {code}");
        }
        return Err("手机未接受开发者映像");
    }
    match d.get("error").and_then(plist::Value::as_signed_integer) {
        Some(0) => Ok(()),
        Some(code) => {
            println!("映像服务返回错误代码 {code}");
            Err("映像服务拒绝本次加载")
        }
        // 某些设备有时返回不带 error 的字典。它仅允许进入独立复查，
        // 绝不替代 check_after 对目标版本和服务握手的实机验证。
        None if !d.is_empty() && !d.contains_key("error") => {
            println!("应答没有数值状态，需重新连接手机核对登记版本和服务");
            Ok(())
        }
        None => Err("映像应答为空或状态格式异常"),
    }
}

// 使用 idevice 的标准文件流实现。分开处理临时参数，并同时接收主通道和回复通道。
async fn exchange(
    meter: Meter,
    req: CryptexInstallRequest,
    sent: tokio::sync::oneshot::Sender<()>,
) -> Check<()> {
    let stats = meter.stats.clone();
    let mut client = RemoteXpcClient::new(meter)
        .await
        .map_err(|_| "映像服务连接失败")?;
    client
        .do_handshake()
        .await
        .map_err(|_| "映像握手发送失败")?;
    // 先处理手机的 SETTINGS 和流量窗口，再宣布上传。recv_any 在中断后会保留未完成的帧。
    let ready = tokio::time::timeout(Duration::from_millis(800), client.recv_any()).await;
    if ready.is_ok() || stats.settings.load(Relaxed) == 0 {
        return Err("映像服务未正常完成初始协商");
    }
    let items = [
        ("image", req.image),
        ("trustcache", req.trustcache),
        ("im4m", req.im4m),
        ("info", req.info),
        ("volumehash", req.volumehash),
    ];
    let mut options = Dictionary::new();
    for (key, num) in [
        ("client-version", CLIENT_VERSION),
        ("auth", req.auth),
        ("persistence", req.persistence),
        ("nonce-persistence", req.nonce_persistence),
    ] {
        options.insert(key.into(), X::UInt64(num));
    }
    options.insert("image-type-index".into(), X::Int64(req.image_type_index));
    options.insert(
        "cryptex1-properties".into(),
        X::Dictionary(req.cryptex1_properties),
    );
    for (id, (name, data)) in items.iter().enumerate() {
        let mut size = Dictionary::new();
        size.insert("s".into(), X::UInt64(data.len() as u64));
        options.insert(
            (*name).into(),
            X::FileTransfer {
                msg_id: id as u64 + 1,
                data: Box::new(X::Dictionary(size)),
            },
        );
    }
    let mut message = Dictionary::new();
    message.insert("routine".into(), X::String("install".into()));
    message.insert("argv".into(), X::Dictionary(options));
    client
        .send_object(message, true)
        .await
        .map_err(|_| "无法发送映像提交请求")?;
    for (id, (_, data)) in items.into_iter().enumerate() {
        client
            .send_file_transfer(id as u64 + 1, &data)
            .await
            .map_err(|_| "开发者映像传输中断")?;
    }
    stats.upload.submitted();
    let _ = sent.send(());
    let result = client.recv_any().await.map_err(|e| {
        println!("映像回复错误 {} / {}", e.code(), e.sub_code());
        "手机未确认开发者映像状态"
    })?;
    reply(result)
}

pub(crate) async fn submit(
    socket: IdeviceSocket,
    req: CryptexInstallRequest,
    sent: tokio::sync::oneshot::Sender<()>,
    notify: impl FnMut(UploadStage),
) -> Check<()> {
    let stats = Arc::new(Stats::default());
    let meter = Meter {
        socket,
        stats: stats.clone(),
        counts: Counts::default(),
    };
    let start = Instant::now();
    let result = stats
        .upload
        .supervise(exchange(meter, req, sent), notify)
        .await;
    println!(
        "映像传输与应答用时 {} 秒，累计写入 {} 字节，收到 {} 字节，已发出 {} 个结束帧",
        start.elapsed().as_secs(),
        stats.tx.load(Relaxed),
        stats.rx.load(Relaxed),
        stats.ends.load(Relaxed)
    );
    println!(
        "手机有回复的文件流数 {}，主通道及回复通道数据帧数 {}",
        stats.accepted.load(Relaxed).count_ones(),
        stats.reply.load(Relaxed)
    );
    result
}

// 上游 do_handshake() 完成只说明本端已写出。另等对端的 SETTINGS 并应答，再等它确认本端设置。
pub async fn board_handshake(stream: IdeviceSocket) -> Check<()> {
    let (mut rx, mut tx) = tokio::io::split(stream);
    {
        let socket = tokio::io::join(tokio::io::empty(), &mut tx);
        let mut client = RemoteXpcClient::new(socket)
            .await
            .map_err(|_| "无法发出服务连接前言")?;
        client.do_handshake().await.map_err(|_| "服务握手未发出")?;
    }
    control(&mut rx, &mut tx).await
}

async fn control(
    rx: &mut (impl AsyncRead + Unpin),
    tx: &mut (impl AsyncWrite + Unpin),
) -> Check<()> {
    let (mut settings, mut ack) = (false, false);
    for _ in 0..16 {
        let mut h = [0u8; 9];
        rx.read_exact(&mut h)
            .await
            .map_err(|_| "剪贴板服务在确认握手前断开")?;
        let n = u32::from_be_bytes([0, h[0], h[1], h[2]]) as usize;
        let id = u32::from_be_bytes([h[5] & 0x7f, h[6], h[7], h[8]]);
        match (h[3], h[4], id) {
            (4, 0, 0) if n <= 4096 && n.is_multiple_of(6) => {
                let mut buf = vec![0; n];
                rx.read_exact(&mut buf)
                    .await
                    .map_err(|_| "手机的连接设置不完整")?;
                tx.write_all(&[0, 0, 0, 4, 1, 0, 0, 0, 0])
                    .await
                    .map_err(|_| "未能确认手机的连接设置")?;
                tx.flush().await.map_err(|_| "连接设置无法确认")?;
                settings = true;
            }
            (4, 1, 0) if n == 0 => ack = true,
            (1, 4, 1 | 3) if n == 0 => {}
            (8, _, _) if n == 4 => {
                rx.read_u32().await.map_err(|_| "手机的流量控制帧不完整")?;
            }
            (3 | 7, _, _) => return Err("服务主动结束连接，未确认握手"),
            _ => {
                println!(
                    "控制帧阶段，已收到设置 {settings}，收到对端确认 {ack}，后续帧类型 {}",
                    h[3]
                );
                return Err("服务在确认握手之前返回其他帧，未读取数据载荷");
            }
        }
        if settings && ack {
            return Ok(());
        }
    }
    Err("手机未确认剪贴板服务握手")
}

#[cfg(test)]
mod tests {
    use super::*;
    // 用内存通道收紧流量窗口，核对每个分片和结束标记。无需手机，也不读取真实剪贴板。
    #[tokio::test]
    async fn file_stream_matches_bytes_across_windows_without_second_payload() {
        const N: usize = 17 * 1024 * 1024 + 713;
        let mut data = vec![0x59; N];
        for (i, byte) in data.iter_mut().step_by(997).enumerate() {
            *byte = i as u8;
        }
        let (link, mut reader) = tokio::io::duplex(32 * 1024);
        let sender = async {
            let mut client = RemoteXpcClient::new(link).await.unwrap();
            client.send_file_transfer(1, &data).await.unwrap();
        };
        let verifier = async {
            let mut magic = [0u8; 24];
            reader.read_exact(&mut magic).await.unwrap();
            assert_eq!(&magic, b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n");
            let (mut opened, mut preamble) = (false, false);
            let (mut count, mut offset, mut grant) = (0, 0, 0u32);
            let mut frame = vec![0; 16 * 1024];
            loop {
                let mut head = [0u8; 9];
                reader.read_exact(&mut head).await.unwrap();
                let len = u32::from_be_bytes([0, head[0], head[1], head[2]]) as usize;
                assert_eq!(head[5..], 5u32.to_be_bytes());
                reader.read_exact(&mut frame[..len]).await.unwrap();
                match (head[3], head[4], len) {
                    (1, 4, 0) if !opened => opened = true,
                    (0, 0, 1..) if opened && !preamble => preamble = true,
                    (0, 0, 1..) if preamble => {
                        assert_eq!(&frame[..len], &data[offset..offset + len]);
                        offset += len;
                        count += 1;
                        if count == 1 {
                            // 明确制造背压，便于在单项测试进程中测量峰值。
                            sleep(Duration::from_millis(100)).await;
                        }
                    }
                    (0, 1, 0) if preamble => break,
                    _ => panic!("出现意外的文件流帧"),
                }
                grant += len as u32;
                if grant >= 32 * 1024 && offset < N - 16384 {
                    for stream in [0u8, 5u8] {
                        reader
                            .write_all(&[0, 0, 4, 8, 0, 0, 0, 0, stream])
                            .await
                            .unwrap();
                        reader.write_u32(grant).await.unwrap();
                    }
                    grant = 0;
                }
            }
            assert_eq!(offset, N);
            assert_eq!(count, N.div_ceil(16384));
        };
        tokio::time::timeout(Duration::from_secs(15), async {
            tokio::join!(sender, verifier)
        })
        .await
        .expect("内存文件流没有按期完成");
    }

    #[test]
    fn count_only_own_control_headers() {
        let mut frame = vec![0, 0, 0, 4, 0, 0, 0, 0, 0];
        for port in [1, 3, 5, 7, 7, 9, 11, 13, 15] {
            frame.extend([0, 0, 3, 0, 0, 0, 0, 0, port, 3, 2, 1]);
        }
        for size in [1, 5, 9, 17, 1024] {
            let stats = Stats::default();
            let mut counts = Counts::default();
            for part in frame.chunks(size) {
                counts.update(part, &stats);
            }
            assert_eq!(stats.settings.load(Relaxed), 1);
            assert_eq!(stats.reply.load(Relaxed), 2);
            assert_eq!(stats.accepted.load(Relaxed).count_ones(), 5);
            assert_eq!((counts.used, counts.skip), (0, 0));
        }
    }
    #[test]
    fn refuse_uncertain_image_result() {
        let mut d = plist::Dictionary::new();
        assert!(reply(d.clone().into()).is_err());
        d.insert("argv".into(), plist::Dictionary::new().into());
        assert!(reply(d.clone().into()).is_ok());
        d.insert("error".into(), false.into());
        assert!(reply(d.clone().into()).is_err());
        d.insert("error".into(), 1u32.into());
        assert!(reply(d.clone().into()).is_err());
        d.insert("error".into(), 0u32.into());
        assert!(reply(d.clone().into()).is_ok());
        d.insert("cferr".into(), false.into());
        assert!(reply(d.into()).is_err());
    }
    const SETTINGS: [u8; 9] = [0, 0, 0, 4, 0, 0, 0, 0, 0];
    const ACK: [u8; 9] = [0, 0, 0, 4, 1, 0, 0, 0, 0];
    #[tokio::test]
    async fn allow_only_empty_channel_headers_and_window_updates() {
        let frames = [SETTINGS, [0, 0, 0, 1, 4, 0, 0, 0, 3], ACK].concat();
        assert!(
            control(&mut frames.as_slice(), &mut Vec::new())
                .await
                .is_ok()
        );
        let frames = [
            SETTINGS.as_slice(),
            &[0, 0, 4, 8, 0, 0, 0, 0, 0, 0, 0, 0, 4],
            &ACK,
        ]
        .concat();
        assert!(
            control(&mut frames.as_slice(), &mut Vec::new())
                .await
                .is_ok()
        );
    }
    #[tokio::test]
    async fn wait_for_remote_confirmation() {
        for pair in [[SETTINGS, ACK], [ACK, SETTINGS]] {
            let frames = pair.concat();
            let mut tx = Vec::new();
            assert!(control(&mut frames.as_slice(), &mut tx).await.is_ok());
            assert_eq!(tx, ACK);
        }
        for mut short in [
            SETTINGS.as_slice(),
            ACK.as_slice(),
            &[0, 0, 0, 7, 0, 0, 0, 0, 0],
        ] {
            assert!(control(&mut short, &mut Vec::new()).await.is_err());
        }
    }
    #[tokio::test]
    async fn do_not_take_any_data_frame() {
        let mut channel = &[0, 0, 3, 0, 0, 0, 0, 0, 1, 11, 22, 33][..];
        assert!(control(&mut channel, &mut Vec::new()).await.is_err());
        assert_eq!(channel, &[11, 22, 33]);
    }
}
