// SPDX-License-Identifier: GPL-2.0-only
//! 只编入离线测试。手机不会被连接。假设的“反向 SET 占位 + RESOLVE”只在内存双工流验证。
//! 本模块的事件时序由测试控制，协议没有提供「用户刚刚按下粘贴」的可信事件。
//! 严禁将这组自建对端的请求或 SET_REPLY 计入真实 iPhone 验收。
use super::*;
use idevice::xpc::XPCMessage;

const PNG: &str = "public.png";
const N: usize = 270_090;
const PDF: &str = "com.adobe.pdf";
fn proposed_offer(uti: &str, bytes: Option<usize>, flags: bool) -> XPCObject {
    let mut desc = Vec::new();
    if let Some(n) = bytes {
        desc.push(("size", XPCObject::Int64(n as i64)));
    }
    if flags {
        desc.push(("isPromised", XPCObject::Bool(true)));
        desc.push(("isAvailable", XPCObject::Bool(false)));
    }
    let item = map([
        ("types", XPCObject::Array(vec![name(uti)])),
        (
            "data",
            XPCObject::Dictionary([(uti.to_owned(), map(desc))].into_iter().collect()),
        ),
    ]);
    map([
        ("command", name("SET")),
        ("pasteboardName", name(GENERAL)),
        ("items", XPCObject::Array(vec![item])),
        ("sourceMetadata", XPCObject::Null),
    ])
}
fn no_bytes(v: &Value) -> bool {
    match v {
        Value::Dictionary(d) => d.values().all(no_bytes),
        Value::Array(a) => a.iter().all(no_bytes),
        Value::Data(_) => false,
        _ => true,
    }
}
fn matches(request: &Value, uti: &str) -> bool {
    let Some(d) = request.as_dictionary() else {
        return false;
    };
    d.len() == 4
        && d.get("command").and_then(Value::as_string) == Some("RESOLVE")
        && d.get("pasteboardName").and_then(Value::as_string) == Some(GENERAL)
        && d.get("itemIndex").and_then(Value::as_signed_integer) == Some(0)
        && d.get("type").and_then(Value::as_string) == Some(uti)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Trial {
    AwaitingAck,
    Rejected,
    OnlyAck,
    Early,
    Stale,
    SimulatedDelivery,
}
struct Checkpoint {
    state: Trial,
    version: u32,
    uti: &'static str,
    reads: u32,
}
impl Checkpoint {
    fn new() -> Self {
        Self::with(PNG)
    }
    fn with(uti: &'static str) -> Self {
        Self {
            uti,
            state: Trial::AwaitingAck,
            version: 73,
            reads: 0,
        }
    }
    fn observe(&mut self, msg: &Value, after_paste: bool, version: u32, enabled: bool) -> bool {
        let Some(d) = msg.as_dictionary() else {
            return false;
        };
        if self.state == Trial::AwaitingAck
            && d.get("command").and_then(Value::as_string) == Some("SET_REPLY")
        {
            self.state = if d.contains_key("error")
                || d.get("success").and_then(Value::as_boolean) == Some(false)
            {
                Trial::Rejected
            } else {
                Trial::OnlyAck
            };
            return false;
        }
        if !matches(msg, self.uti) {
            return false;
        }
        if !matches!(self.state, Trial::OnlyAck | Trial::AwaitingAck) {
            return false;
        }
        if !after_paste || self.state == Trial::AwaitingAck {
            self.state = Trial::Early;
            return false;
        }
        if version != self.version || !enabled {
            self.state = Trial::Stale;
            return false;
        }
        self.state = Trial::SimulatedDelivery;
        self.reads += 1;
        true
    }
}
fn ack() -> XPCObject {
    map([("command", name("SET_REPLY"))])
}
fn request(uti: &str) -> XPCObject {
    map([
        ("command", name("RESOLVE")),
        ("pasteboardName", name(GENERAL)),
        ("itemIndex", XPCObject::Int64(0)),
        ("type", name(uti)),
    ])
}

#[test]
fn descriptor_is_small_and_does_not_embed_source() {
    for (uti, size) in [(PNG, N), ("com.adobe.pdf", 5usize * 1024 * 1024 * 1024)] {
        for flags in [false, true] {
            let raw = XPCMessage::new(None, Some(proposed_offer(uti, Some(size), flags)), None)
                .encode(1)
                .unwrap();
            assert!(raw.len() < 1024);
            let round = XPCMessage::decode(&raw)
                .unwrap()
                .message
                .unwrap()
                .to_plist();
            assert!(no_bytes(&round));
            let item = &get(&round, "items").as_array().unwrap()[0];
            assert_eq!(
                get(get(get(item, "data"), uti), "size").as_signed_integer(),
                Some(size as i64)
            );
            std::println!(
                "候选描述 {uti}，附加假设标志 {flags}，声明 {size} 字节，XPC {} 字节，源内容零读取",
                raw.len()
            );
        }
    }
}
#[test]
fn ack_push_reject_and_early_access_are_not_paste() {
    let reply = ack().to_plist();
    let good = request(PNG).to_plist();
    let mut a = Checkpoint::new();
    assert!(!a.observe(&reply, false, 73, true));
    for msg in [
        map([("command", name("PUSH"))]),
        map([("command", name("DATA"))]),
        request("public.file-url"),
        request("public.utf8-plain-text"),
    ] {
        assert!(!a.observe(&msg.to_plist(), true, 73, true));
        assert_eq!(a.state, Trial::OnlyAck)
    }
    assert!(!a.observe(&good, false, 73, true));
    assert_eq!(a.state, Trial::Early);
    assert!(!a.observe(&good, true, 73, true));
    assert_eq!(a.reads, 0);
    for (seq, enabled) in [(74, true), (73, false)] {
        let mut b = Checkpoint::new();
        b.observe(&reply, false, 73, true);
        assert!(!b.observe(&good, true, seq, enabled));
        assert_eq!(b.state, Trial::Stale);
        assert_eq!(b.reads, 0)
    }
    let mut c = Checkpoint::new();
    let err = map([
        ("command", name("SET_REPLY")),
        ("error", name("unsupported")),
    ])
    .to_plist();
    assert!(!c.observe(&err, false, 73, true));
    assert!(!c.observe(&good, true, 73, true));
    assert_eq!(c.state, Trial::Rejected);
    let mut d = Checkpoint::new();
    assert!(!d.observe(&good, true, 73, true));
    assert_eq!(d.state, Trial::Early);
    let mut a = Checkpoint::new();
    a.observe(&reply, false, 73, true);
    for (field, replacement) in [
        ("pasteboardName", name("private")),
        ("itemIndex", XPCObject::Int64(1)),
        ("someOtherField", name("ignore")),
    ] {
        let mut msg = good.clone();
        msg.as_dictionary_mut()
            .unwrap()
            .insert(field.into(), replacement.to_plist());
        assert!(!a.observe(&msg, true, 73, true));
    }
    assert_eq!(a.reads, 0);
}
#[tokio::test]
async fn real_client_set_requires_inline_even_for_empty_data() {
    let (a, mut peer, relay) = channels().await;
    let mut client = PasteboardServiceClient::new(a);
    let png = make_png();
    let from_windows = async {
        client.set_image(&png, PNG, GENERAL).await.unwrap();
        client.set_image(&[], PNG, GENERAL).await.unwrap();
        client.set_text("NC-offline-23", GENERAL).await.unwrap()
    };
    let wire = async {
        for bytes in [png.as_slice(), b"".as_slice(), b"NC-offline-23".as_slice()] {
            let v = peer.recv().await.unwrap();
            let item = &get(&v, "items").as_array().unwrap()[0];
            let data = get(item, "data").as_dictionary().unwrap();
            for p in data.values() {
                assert_eq!(get(p, "data").as_data(), Some(bytes));
                assert!(!p.as_dictionary().unwrap().contains_key("size"));
            }
            peer.send_object(ack(), false).await.unwrap();
        }
    };
    tokio::time::timeout(Duration::from_secs(7), async {
        tokio::join!(from_windows, wire);
    })
    .await
    .unwrap();
    relay.abort();
}
#[tokio::test]
async fn set_image_return_value_is_not_proof_of_acceptance() {
    let (win, mut peer, relay) = channels().await;
    let mut client = PasteboardServiceClient::new(win);
    let rejected = async {
        let set = peer.recv().await.unwrap();
        assert_eq!(get(&set, "command").as_string(), Some("SET"));
        peer.send_object(
            map([
                ("command", name("SET_REPLY")),
                ("success", XPCObject::Bool(false)),
                ("error", name("unsupported")),
            ]),
            false,
        )
        .await
        .unwrap();
    };
    let from_win = async {
        // 固定 0.1.68 的调用边界，若未来库开始报错则应更新这项对照。
        let png = make_png();
        let result = client.set_image(&png, PNG, GENERAL).await;
        assert!(result.is_ok(), "库已开始识别否定回复，需要复核");
    };
    tokio::time::timeout(Duration::from_secs(7), async {
        tokio::join!(rejected, from_win);
    })
    .await
    .unwrap();
    relay.abort();
}
fn fixture(uti: &str) -> pixels::Bytes {
    match uti {
        PNG => make_png(),
        PDF => pixels::Bytes::new(b"%PDF-1.7\n%NC-offline-only\n%%EOF".to_vec()),
        _ => panic!("禁止读取测试范围之外的格式"),
    }
}
#[tokio::test]
async fn speculative_reverse_requires_an_actual_provider_request() {
    // 第三种描述完全不预读像素或预估编码长度，适用于 Windows 只提供 DIB 的情况。
    // PDF 仅用固定的标识字节验证按需交付，不表示文件名或系统文件粘贴成功。
    for (uti, len, flags) in [
        (PNG, Some(N), false),
        (PNG, Some(N), true),
        (PNG, None, false),
        (PDF, None, false),
    ] {
        let (mut win, mut other, relay) = channels().await;
        let mut check = Checkpoint::with(uti);
        let bytes_read = std::cell::Cell::new(0usize);
        let simulated_paste = tokio::sync::Notify::new();
        let to_host = async {
            let proposal = other.recv().await.unwrap();
            assert_eq!(get(&proposal, "command").as_string(), Some("SET"));
            assert!(no_bytes(&proposal));
            let item = &get(&proposal, "items").as_array().unwrap()[0];
            let desc = get(get(item, "data"), uti).as_dictionary().unwrap();
            assert_eq!(
                desc.get("size").and_then(Value::as_signed_integer),
                len.map(|v| v as i64)
            );
            if len.is_none() {
                assert!(desc.is_empty());
            }
            other.send_object(ack(), false).await.unwrap();
            simulated_paste.notified().await;
            assert_eq!(bytes_read.get(), 0);
            // 明确控制模拟粘贴事件，随后让另一份客户端库发出 RESOLVE。
            let mut requester = PasteboardServiceClient::new(other);
            let response = requester.resolve(GENERAL, 0, uti).await.unwrap().unwrap();
            assert_eq!(response.as_slice(), fixture(uti).as_slice());
        };
        let from_host = async {
            let proposal = proposed_offer(uti, len, flags);
            let wire = XPCMessage::new(None, Some(proposal.clone()), None)
                .encode(1)
                .unwrap()
                .len();
            win.send_object(proposal, true).await.unwrap();
            let msg = win.recv().await.unwrap();
            assert!(!check.observe(&msg, false, 73, true));
            assert_eq!(check.state, Trial::OnlyAck);
            assert_eq!(check.reads, 0);
            assert!(
                tokio::time::timeout(Duration::from_millis(35), win.recv_any())
                    .await
                    .is_err()
            );
            assert_eq!(bytes_read.get(), 0);
            simulated_paste.notify_one();
            let call = win.recv_any().await.unwrap();
            assert!(check.observe(&call, true, 73, true));
            // 第一次生成源内容。在此之前连合成源图片的编码函数也不调用。
            let data = fixture(uti);
            bytes_read.set(data.len());
            let answer = map([
                ("command", name("DATA")),
                ("data", XPCObject::Data(data.to_vec())),
            ]);
            win.send_object(answer, false).await.unwrap();
            assert!(!check.observe(&call, true, 73, true));
            assert_eq!(check.reads, 1);
            std::println!(
                "模拟请求 {uti} 声明长度 {len:?} 描述 {wire} B，触发前 0 B，触发后 {} B",
                bytes_read.get()
            );
        };
        tokio::time::timeout(Duration::from_secs(7), async {
            tokio::join!(to_host, from_host);
        })
        .await
        .unwrap();
        relay.abort();
    }
}

// 独立对照，不借用 channels 的流号互换。内存对端只产生固定的小型消息。
// 取值对应本地固定版 idevice 的 XPCFlag。本试验不推断真机要求使用哪一种应答。
const XPC_DATA: u32 = 0x101;
const XPC_WANT: u32 = 0x10000;
const XPC_REPLY: u32 = 0x20000;
async fn read_small(io: &mut tokio::io::DuplexStream) -> (u32, XPCMessage) {
    loop {
        let mut header = [0u8; 9];
        io.read_exact(&mut header).await.unwrap();
        let size = u32::from_be_bytes([0, header[0], header[1], header[2]]) as usize;
        assert!(size <= 16384);
        let mut data = vec![0u8; size];
        io.read_exact(&mut data).await.unwrap();
        if header[3] != 0 {
            continue;
        }
        let stream = u32::from_be_bytes(header[5..9].try_into().unwrap());
        return (stream, XPCMessage::decode(&data).unwrap());
    }
}
async fn write_small(
    io: &mut tokio::io::DuplexStream,
    stream: u32,
    transaction: u64,
    flags: u32,
    obj: XPCObject,
) {
    use tokio::io::AsyncWriteExt;
    let mut wrapped = XPCMessage::new(None, Some(obj), Some(transaction));
    wrapped.flags = flags;
    let body = wrapped.encode(transaction).unwrap();
    assert!(body.len() <= 16384);
    let mut header = [0u8; 9];
    header[..3].copy_from_slice(&(body.len() as u32).to_be_bytes()[1..]);
    header[5..].copy_from_slice(&stream.to_be_bytes());
    io.write_all(&header).await.unwrap();
    io.write_all(&body).await.unwrap();
}
#[tokio::test]
async fn direct_root_requests_and_public_reply_identity() {
    let (local, mut remote) = duplex(65536);
    let mut api = RemoteXpcClient::new(local).await.unwrap();
    let mut preface = [0u8; 24];
    remote.read_exact(&mut preface).await.unwrap();
    assert_eq!(&preface, b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n");
    let check = async {
        api.send_object(proposed_offer(PNG, None, false), true)
            .await
            .unwrap();
        let (stream, set) = read_small(&mut remote).await;
        assert_eq!((stream, set.flags), (1, XPC_DATA | XPC_WANT));
        assert!(no_bytes(&set.message.unwrap().to_plist()));
        write_small(
            &mut remote,
            3,
            set.message_id.unwrap(),
            XPC_DATA | XPC_REPLY,
            ack(),
        )
        .await;
        assert_eq!(
            get(&api.recv().await.unwrap(), "command").as_string(),
            Some("SET_REPLY")
        );
        // 两次完全相同的请求使用不同事务号。公开入口仅返回字典，无法区分这两个事务。
        let mut first = None;
        for transaction in [93, 101] {
            write_small(
                &mut remote,
                1,
                transaction,
                XPC_DATA | XPC_WANT,
                request(PNG),
            )
            .await;
            let got = api.recv_any().await.unwrap();
            assert!(matches(&got, PNG));
            if let Some(ref last) = first {
                assert_eq!(&got, last)
            } else {
                first = Some(got)
            }
            // 仅发固定的无内容答复用于检查封装；没有文件读取或剪贴板操作。
            let empty = map([("command", name("DATA")), ("data", XPCObject::Null)]);
            api.send_object(empty, false).await.unwrap();
            let (stream, out) = read_small(&mut remote).await;
            let id = out.message_id.unwrap();
            assert_eq!(
                get(&out.message.unwrap().to_plist(), "command").as_string(),
                Some("DATA")
            );
            assert_eq!((stream, id, out.flags), (1, 1, XPC_DATA));
            assert_ne!(id, transaction);
            std::println!(
                "无通道变换，模拟请求号 {transaction}，公开发送接口输出流 {stream}、编号 {id}、回复标志 {}",
                out.flags & XPC_REPLY != 0
            );
        }
    };
    tokio::time::timeout(Duration::from_secs(3), check)
        .await
        .unwrap()
}

// 与公开发送入口并列的对照组。只用于小型离线样本，要求明确授权、目标类型、
// 时序和编号匹配。这里选择流 3 和 Reply 位是试验假设，未经 iOS 证实。
async fn answer_bound_trial(
    io: &mut tokio::io::DuplexStream,
    trial: &mut Checkpoint,
    after_paste: bool,
    version: u32,
    enabled: bool,
) -> bool {
    let (stream, wrapped) = read_small(io).await;
    let Some(tag) = wrapped.message_id.filter(|id| *id != 0) else {
        return false;
    };
    if stream != 1 || wrapped.flags != (XPC_DATA | XPC_WANT) {
        return false;
    }
    let Some(message) = wrapped.message else {
        return false;
    };
    if !trial.observe(&message.to_plist(), after_paste, version, enabled) {
        return false;
    }
    let mut dib = pixels::Bytes::new(vec![0; 48]);
    for (offset, field) in [40u32, 2, 1, 0x180001].into_iter().enumerate() {
        dib[offset * 4..offset * 4 + 4].copy_from_slice(&field.to_le_bytes());
    }
    dib[40..].copy_from_slice(&[30, 40, 60, 90, 100, 240, 0, 0]);
    let png = pixels::encode(pixels::normalize_owned(dib).unwrap()).unwrap();
    let answer = map([
        ("command", name("DATA")),
        ("data", XPCObject::Data(png.to_vec())),
    ]);
    write_small(io, 3, tag, XPC_DATA | XPC_REPLY, answer).await;
    true
}

#[tokio::test]
async fn trial_envelope_keeps_request_number_and_rejects_replay() {
    let exchange = async {
        for tag in [93, 101] {
            let (mut computer, mut consumer) = duplex(32768);
            let mut trial = Checkpoint::new();
            assert!(!trial.observe(&ack().to_plist(), false, 73, true));
            for (stream, transaction, flags) in [
                (3, tag, XPC_DATA | XPC_WANT),
                (1, 0, XPC_DATA | XPC_WANT),
                (1, tag, XPC_DATA),
            ] {
                write_small(&mut consumer, stream, transaction, flags, request(PNG)).await;
                assert!(!answer_bound_trial(&mut computer, &mut trial, true, 73, true).await);
            }
            assert_eq!(trial.reads, 0);
            write_small(&mut consumer, 1, tag, XPC_DATA | XPC_WANT, request(PNG)).await;
            assert!(answer_bound_trial(&mut computer, &mut trial, true, 73, true).await);
            let (stream, received) = read_small(&mut consumer).await;
            assert_eq!(
                (stream, received.message_id, received.flags),
                (3, Some(tag), XPC_DATA | XPC_REPLY)
            );
            let payload = received.message.unwrap().to_plist();
            assert_eq!(get(&payload, "command").as_string(), Some("DATA"));
            let png = get(&payload, "data").as_data().unwrap();
            let dib = pixels::decode(png, false).unwrap();
            assert_eq!(&dib[124..], &[30, 40, 60, 255, 90, 100, 240, 255]);
            write_small(&mut consumer, 1, tag, XPC_DATA | XPC_WANT, request(PNG)).await;
            assert!(!answer_bound_trial(&mut computer, &mut trial, true, 73, true).await);
            assert_eq!(trial.reads, 1);
            std::println!(
                "保留事务号对照使用模拟请求号 {tag}，应答流 {stream}，编号相同，像素一致，重复请求已拒绝"
            );
        }
    };
    tokio::time::timeout(Duration::from_secs(3), exchange)
        .await
        .unwrap();
}
