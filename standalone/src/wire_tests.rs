// SPDX-License-Identifier: GPL-2.0-only
//! 两端均为进程内测试端点。调用真实 idevice 的 XPC / HTTP2 分帧和剪贴板服务序列化，
//! 不在任何网络端口监听，不使用配对数据、身份、剪贴板或开发者映像。
use crate::{media, pixels};
use idevice::{
    RemoteXpcClient,
    core_device::{
        DataInclusionPolicy as Policy, GENERAL_PASTEBOARD as GENERAL, PasteboardServiceClient,
    },
    xpc::XPCObject,
};
use plist::Value;
use std::time::Duration;
use tokio::io::{AsyncReadExt, duplex};
fn map(items: impl IntoIterator<Item = (&'static str, XPCObject)>) -> XPCObject {
    XPCObject::Dictionary(items.into_iter().map(|(k, v)| (k.into(), v)).collect())
}
fn name(s: &str) -> XPCObject {
    XPCObject::String(s.to_owned())
}
fn get<'a>(p: &'a Value, k: &str) -> &'a Value {
    p.as_dictionary().unwrap().get(k).unwrap()
}
fn reply(uti: &str, bytes: &[u8], promised: bool, revision: i64) -> XPCObject {
    let data = if promised {
        map([("size", XPCObject::Int64(bytes.len() as i64))])
    } else {
        map([("data", XPCObject::Data(bytes.to_vec()))])
    };
    reply_payload(uti, data, revision)
}
fn reply_payload(uti: &str, data: XPCObject, revision: i64) -> XPCObject {
    let item = map([
        ("types", XPCObject::Array(vec![name(uti)])),
        (
            "data",
            XPCObject::Dictionary([(uti.to_string(), data)].into_iter().collect()),
        ),
    ]);
    let meta = map([
        ("changeCount", XPCObject::Int64(revision)),
        ("pasteboardName", name(GENERAL)),
    ]);
    map([
        ("command", name("PULL_REPLY")),
        (
            "pasteboard",
            map([("items", XPCObject::Array(vec![item])), ("metadata", meta)]),
        ),
    ])
}
fn make_png() -> pixels::Bytes {
    let mut b = pixels::Bytes::new(vec![0; 40 + 320 * 240 * 4]);
    for (i, v) in [40u32, 320, 240, 0x200001].into_iter().enumerate() {
        b[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes())
    }
    let mut seed = 882_167u32;
    for v in &mut b[40..] {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        *v = (seed >> 24) as u8
    }
    let png = pixels::encode(pixels::normalize_owned(b).unwrap()).unwrap();
    assert!(png.len() > 65535, "测试必须覆盖跨初始流控窗口");
    png
}
// 两端都使用客户端库。把对端发出的 root DATA 路由至本端 reply，窗口更新也反向对应。
// 只改 HTTP/2 帧头的 stream ID，数据报文、长度、分帧、流控增量均来自真实库。
async fn pipe(
    mut r: impl tokio::io::AsyncRead + Unpin,
    mut w: impl tokio::io::AsyncWrite + Unpin,
) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt;
    let mut buffer = [0; 16384];
    loop {
        let mut head = [0u8; 9];
        r.read_exact(&mut head).await?;
        let len = u32::from_be_bytes([0, head[0], head[1], head[2]]) as usize;
        assert!(len <= buffer.len());
        let body = &mut buffer[..len];
        r.read_exact(body).await?;
        head[8] = match head[8] {
            1 => 3,
            3 => 1,
            other => other,
        };
        w.write_all(&head).await?;
        w.write_all(body).await?;
    }
}
type Client = RemoteXpcClient<tokio::io::DuplexStream>;
async fn channels() -> (
    Client,
    Client,
    tokio::task::JoinHandle<std::io::Result<((), ())>>,
) {
    let (a, mut a_pipe) = duplex(24576);
    let (b, mut b_pipe) = duplex(24576);
    let client = RemoteXpcClient::new(a).await.unwrap();
    let peer = RemoteXpcClient::new(b).await.unwrap();
    // 客户端构造器发送 HTTP2 前言。先检查前言，再转发库生成的帧。
    for io in [&mut a_pipe, &mut b_pipe] {
        let mut prefix = [0; 24];
        io.read_exact(&mut prefix).await.unwrap();
        assert_eq!(&prefix, b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n");
    }
    let (ar, aw) = tokio::io::split(a_pipe);
    let (br, bw) = tokio::io::split(b_pipe);
    let relay = tokio::spawn(async move { tokio::try_join!(pipe(ar, bw), pipe(br, aw)) });
    (client, peer, relay)
}
// 回放经过和发布版相同的库、阈值参数和解码器。每次调用使用隔离的内存管道。
pub async fn metadata(offer: media::Offer) {
    let (raw, mut peer, relay) = channels().await;
    let mut client = PasteboardServiceClient::new(raw);
    let response = async {
        let req = peer.recv().await.unwrap();
        assert_eq!(get(&req, "command").as_string(), Some("PULL"));
        assert!(
            get(get(&req, "dataPolicy"), "allPromised")
                .as_dictionary()
                .is_some()
        );
        let value = map([("size", XPCObject::Int64(offer.size.unwrap() as i64))]);
        peer.send_object(
            reply_payload(offer.format.uti(), value, offer.revision),
            false,
        )
        .await
        .unwrap()
    };
    let (snapshot, ()) = tokio::join!(
        client.get_with_policy(GENERAL, Policy::AllPromised),
        response
    );
    let snapshot = snapshot.unwrap();
    assert!(snapshot.image().is_none());
    assert_eq!(media::inspect(&snapshot), Some(offer));
    relay.abort();
}
pub async fn fetch(offer: media::Offer, bytes: &[u8]) -> crate::Result<Option<pixels::Bytes>> {
    let (raw, mut peer, relay) = channels().await;
    let mut client = PasteboardServiceClient::new(raw);
    let response = async {
        let req = peer.recv().await.unwrap();
        assert_eq!(get(&req, "command").as_string(), Some("PULL"));
        let threshold =
            get(get(get(&req, "dataPolicy"), "thresholdData"), "bytes").as_signed_integer();
        assert_eq!(threshold, Some(bytes.len() as i64 + 1));
        peer.send_object(
            reply(offer.format.uti(), bytes, false, offer.revision),
            false,
        )
        .await
        .unwrap()
    };
    let (body, ()) = tokio::join!(crate::engine::fetch_image(&mut client, offer), response);
    relay.abort();
    body
}
pub async fn immediate_set(png: &[u8]) -> pixels::Bytes {
    let (raw, mut peer, relay) = channels().await;
    let mut client = PasteboardServiceClient::new(raw);
    let response = async {
        let req = peer.recv().await.unwrap();
        assert_eq!(get(&req, "command").as_string(), Some("SET"));
        let item = &get(&req, "items").as_array().unwrap()[0];
        let blob = get(get(get(item, "data"), "public.png"), "data")
            .as_data()
            .unwrap();
        assert_eq!(blob, png);
        peer.send_object(map([("command", name("SET_REPLY"))]), false)
            .await
            .unwrap();
        pixels::Bytes::new(blob.to_vec())
    };
    let (result, bytes) = tokio::join!(client.set_image(png, "public.png", GENERAL), response);
    result.unwrap();
    relay.abort();
    bytes
}
#[path = "reverse_probe.rs"]
mod reverse_probe;
#[tokio::test]
async fn xpc_multipart_duplex_and_file_policy() {
    let (raw, mut peer, relay) = channels().await;
    let mut client = PasteboardServiceClient::new(raw);
    let png = make_png();
    let simulated_phone = async {
        for ready in [false, true] {
            let req = peer.recv().await.unwrap();
            std::println!("收到元数据/正文请求 {ready}");
            assert_eq!(get(&req, "command").as_string(), Some("PULL"));
            let policy = get(&req, "dataPolicy");
            if ready {
                assert_eq!(
                    get(get(policy, "thresholdData"), "bytes").as_signed_integer(),
                    Some((png.len() + 1) as i64)
                );
            } else {
                assert!(get(policy, "allPromised").as_dictionary().is_some())
            }
            peer.send_object(reply("public.png", &png, !ready, 42), false)
                .await
                .unwrap();
        }
        let req = peer.recv().await.unwrap();
        assert_eq!(get(&req, "command").as_string(), Some("SET"));
        assert_eq!(get(&req, "pasteboardName").as_string(), Some(GENERAL));
        std::println!("已收到 PNG");
        let item = &get(&req, "items").as_array().unwrap()[0];
        assert_eq!(
            get(item, "types").as_array().unwrap()[0].as_string(),
            Some("public.png")
        );
        assert_eq!(
            get(get(get(item, "data"), "public.png"), "data").as_data(),
            Some(png.as_slice())
        );
        peer.send_object(map([("command", name("SET_REPLY"))]), false)
            .await
            .unwrap();
        for (uti, bytes) in [
            ("public.file-url", b"file:///sample/offline.pdf".as_slice()),
            ("com.adobe.pdf", b"%PDF-1.7\nsynthetic\n%%EOF".as_slice()),
        ] {
            let req = peer.recv().await.unwrap();
            assert_eq!(get(&req, "command").as_string(), Some("PULL"));
            peer.send_object(reply(uti, bytes, false, 43), false)
                .await
                .unwrap();
        }
    };
    let plugin = async {
        let meta = client
            .get_with_policy(GENERAL, Policy::AllPromised)
            .await
            .unwrap();
        assert!(meta.image().is_none());
        std::println!("已返回元数据");
        let offer = media::inspect(&meta).unwrap();
        assert_eq!(offer.size, Some(png.len()));
        let body = client
            .get_with_policy(GENERAL, Policy::Threshold((png.len() + 1) as i64))
            .await
            .unwrap();
        std::println!("已返回图片");
        let decoded = media::image_from(body, offer).unwrap();
        assert_eq!(&decoded, &png);
        std::println!("准备发送 PNG");
        client
            .set_image(&decoded, "public.png", GENERAL)
            .await
            .unwrap();
        std::println!("收到 SET_REPLY");
        for _ in 0..2 {
            let sample = client
                .get_with_policy(GENERAL, Policy::AllPromised)
                .await
                .unwrap();
            assert!(media::inspect(&sample).is_none());
            assert!(!crate::board::unpack(sample, None, 65536).unwrap().candidate);
        }
    };
    tokio::time::timeout(Duration::from_secs(8), async {
        tokio::join!(simulated_phone, plugin);
    })
    .await
    .expect("测试通道超时");
    relay.abort();
    std::println!(
        "进程内双端传输 {} 字节 PNG，原始字节一致，文件路径和内嵌样本未误判",
        png.len()
    );
}
#[cfg(debug_assertions)]
#[test]
fn shell_object_reads_only_requested_ranges() {
    unsafe extern "C" {
        fn nc_test_virtual_file() -> i32;
    }
    let code = unsafe { nc_test_virtual_file() };
    assert_eq!(code, 0, "Shell 分段取数失败 {code:#010x}");
}

// 真机在备忘录复制单图时给出的格式集合。只构造合成元数据，永不嵌入笔记正文。
fn notes(revision: i64) -> XPCObject {
    note_data("public.png", revision)
}
fn note_data(uti: &'static str, revision: i64) -> XPCObject {
    let item = map([
        (
            "types",
            XPCObject::Array(vec![name(uti), name("com.apple.notes.richtext")]),
        ),
        (
            "data",
            map([(uti, map([])), ("com.apple.notes.richtext", map([]))]),
        ),
    ]);
    let meta = map([
        ("changeCount", XPCObject::Int64(revision)),
        ("pasteboardName", name(GENERAL)),
    ]);
    map([
        ("command", name("PULL_REPLY")),
        (
            "pasteboard",
            map([("items", XPCObject::Array(vec![item])), ("metadata", meta)]),
        ),
    ])
}
fn note_image() -> media::Offer {
    media::Offer {
        format: media::Format::NotesPng,
        size: None,
        revision: 26,
    }
}
#[tokio::test]
async fn notes_requests_just_png_and_rejects_unexpected_answers() {
    for case in 0..5 {
        let (raw, mut peer, relay) = channels().await;
        let mut b = PasteboardServiceClient::new(raw);
        let png = make_png();
        let phone = async {
            let meta = peer.recv().await.unwrap();
            assert_eq!(get(&meta, "command").as_string(), Some("PULL"));
            assert!(
                get(get(&meta, "dataPolicy"), "allPromised")
                    .as_dictionary()
                    .is_some()
            );
            peer.send_object(notes(26), false).await.unwrap();
            let req = peer.recv().await.unwrap();
            assert_eq!(get(&req, "command").as_string(), Some("RESOLVE"));
            assert_eq!(get(&req, "type").as_string(), Some("public.png"));
            assert_eq!(get(&req, "itemIndex").as_signed_integer(), Some(0));
            assert_eq!(get(&req, "pasteboardName").as_string(), Some(GENERAL));
            let data = if case == 2 {
                b"not an image".to_vec()
            } else {
                png.to_vec()
            };
            let answer = map([
                ("command", name(if case == 1 { "PUSH" } else { "DATA" })),
                ("data", XPCObject::Data(data)),
                ("errorCode", XPCObject::Int64(i64::from(case == 3))),
            ]);
            peer.send_object(answer, false).await.unwrap();
        };
        let num = std::cell::Cell::new(0);
        let ok = || {
            num.set(num.get() + 1);
            case != 4 || num.get() < 3
        };
        let (out, ()) = tokio::time::timeout(Duration::from_secs(6), async {
            tokio::join!(crate::resolve::fetch(&mut b, note_image(), ok), phone)
        })
        .await
        .unwrap();
        if case == 0 {
            assert_eq!(out.unwrap(), png)
        } else {
            assert!(out.is_none())
        }
        relay.abort();
    }
}
#[tokio::test]
async fn stale_note_or_cancel_between_metadata_and_body_sends_no_resolve() {
    for rev in [26, 27] {
        let (raw, mut peer, relay) = channels().await;
        let mut b = PasteboardServiceClient::new(raw);
        assert!(
            crate::engine::fetch_image(&mut b, note_image())
                .await
                .unwrap()
                .is_none()
        );
        let phone = async {
            let meta = peer.recv().await.unwrap();
            assert!(
                get(get(&meta, "dataPolicy"), "allPromised")
                    .as_dictionary()
                    .is_some()
            );
            peer.send_object(notes(rev), false).await.unwrap();
            assert!(
                tokio::time::timeout(Duration::from_millis(70), peer.recv())
                    .await
                    .is_err()
            );
        };
        let checks = std::cell::Cell::new(0);
        let ok = || {
            checks.set(checks.get() + 1);
            rev != 26 || checks.get() == 1
        };
        let (value, ()) = tokio::time::timeout(Duration::from_secs(4), async {
            tokio::join!(crate::resolve::fetch(&mut b, note_image(), ok), phone)
        })
        .await
        .unwrap();
        assert!(value.is_none());
        relay.abort();
    }
}

#[tokio::test]
async fn pdf_promised_only_and_second_generation_check() {
    use crate::document::{PDF, Pdf};
    for case in 0..7 {
        let (raw, mut peer, relay) = channels().await;
        let mut b = PasteboardServiceClient::new(raw);
        let mut bytes = vec![b' '; 145_607];
        bytes[..9].copy_from_slice(b"%PDF-1.7\n");
        bytes[145_601..].copy_from_slice(b"%%EOF\n");
        let pdf = Pdf {
            revision: 26,
            notes: case != 1,
            size: (case == 1).then_some(bytes.len()),
        };
        let server = async {
            let first = peer.recv().await.unwrap();
            assert_eq!(get(&first, "command").as_string(), Some("PULL"));
            assert!(
                get(get(&first, "dataPolicy"), "allPromised")
                    .as_dictionary()
                    .is_some()
            );
            let meta = match case {
                1 => reply(PDF, &bytes, true, 26),
                2 => note_data(PDF, 27),
                3 => notes(26),
                _ => note_data(PDF, 26),
            };
            peer.send_object(meta, false).await.unwrap();
            if (2..=4).contains(&case) {
                assert!(
                    tokio::time::timeout(Duration::from_millis(75), peer.recv())
                        .await
                        .is_err()
                );
                return;
            }
            let req = peer.recv().await.unwrap();
            assert_eq!(get(&req, "command").as_string(), Some("RESOLVE"));
            assert_eq!(get(&req, "type").as_string(), Some(PDF));
            assert_eq!(get(&req, "itemIndex").as_signed_integer(), Some(0));
            assert_eq!(get(&req, "pasteboardName").as_string(), Some(GENERAL));
            peer.send_object(
                map([
                    ("command", name("DATA")),
                    ("data", XPCObject::Data(bytes.clone())),
                    ("errorCode", XPCObject::Int64(i64::from(case == 5))),
                ]),
                false,
            )
            .await
            .unwrap()
        };
        let checks = std::cell::Cell::new(0);
        let ok = || {
            checks.set(checks.get() + 1);
            !(case == 4 && checks.get() >= 2 || case == 6 && checks.get() >= 3)
        };
        let (data, ()) = tokio::time::timeout(Duration::from_secs(6), async {
            tokio::join!(crate::document::fetch(&mut b, pdf, ok), server)
        })
        .await
        .unwrap();
        if case <= 1 {
            assert_eq!(data.unwrap().as_slice(), &bytes)
        } else {
            assert!(data.is_none())
        }
        relay.abort();
    }
}
