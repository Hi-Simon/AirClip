// SPDX-License-Identifier: GPL-2.0-only
//! 真实 RemoteXPC 握手，另一端为内存设备，不访问系统剪贴板、文件或 Apple 账户。
use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex};

fn announce(parts: &[Part]) -> Option<X> {
    describe(parts, None::<&Pattern>)
}
async fn frame(io: &mut DuplexStream, kind: u8, stream: u32, data: &[u8]) {
    let mut h = [0u8; 9];
    h[..3].copy_from_slice(&(data.len() as u32).to_be_bytes()[1..]);
    h[3] = kind;
    h[5..].copy_from_slice(&stream.to_be_bytes());
    io.write_all(&h).await.unwrap();
    io.write_all(data).await.unwrap();
}
async fn packet(io: &mut DuplexStream) -> (u32, Vec<u8>) {
    loop {
        let mut h = [0u8; 9];
        io.read_exact(&mut h).await.unwrap();
        let n = u32::from_be_bytes([0, h[0], h[1], h[2]]) as usize;
        assert!(n <= 16384);
        let mut data = vec![0; n];
        io.read_exact(&mut data).await.unwrap();
        if h[3] == 0 {
            return (h[8] as u32, data);
        }
    }
}
async fn handshake(io: &mut DuplexStream) -> X {
    let mut magic = [0; 24];
    io.read_exact(&mut magic).await.unwrap();
    assert_eq!(&magic, b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n");
    for (id, n) in [(1, 44), (3, 24), (1, 24)] {
        let (s, b) = packet(io).await;
        assert_eq!((s, b.len()), (id, n))
    }
    let (s, b) = packet(io).await;
    assert_eq!(s, 1);
    XPCMessage::decode(&b).unwrap().message.unwrap()
}
fn message(tag: u64, obj: X, flags: u32) -> Vec<u8> {
    let mut m = XPCMessage::new(None, Some(obj), Some(tag));
    m.flags = 0x101 | flags;
    m.encode(tag).unwrap()
}
fn request(tag: u64, p: Part) -> Vec<u8> {
    message(
        tag,
        map([
            ("command", name("RESOLVE")),
            ("itemIndex", X::Int64(p.index as i64)),
            ("type", name(p.uti)),
            ("pasteboardName", name(BOARD)),
        ]),
        REQUEST,
    )
}
fn ack() -> Vec<u8> {
    message(1, map([("command", name("SET_REPLY"))]), REPLY)
}
#[test]
fn header_and_protocol_max_are_exact() {
    for n in [0, 1, 2, 3, 4, 12345, 66221] {
        let mut b = header(77, n).unwrap();
        b.resize(b.len() + align(n), 0);
        let orig = message(
            77,
            map([("command", name("DATA")), ("data", X::Data(vec![0; n]))]),
            REPLY,
        );
        assert_eq!(b, orig);
    }
    assert!(header(42, DATA).is_some() && header(42, DATA + 1).is_none());
    assert!(
        announce(&[Part {
            index: 1,
            uti: "public.png",
            size: 1
        }])
        .is_none()
    );
}
#[tokio::test]
async fn fragmented_dictionary_and_data_first() {
    for case in 0..6 {
        let (a, mut b) = duplex(2048);
        let result = async {
            let mut dst = Bytes::default();
            let mut f = Frames::start(a, map([("command", name("RESOLVE"))]))
                .await
                .unwrap();
            let ok = f.receive(Some(85001), &mut dst, || true).await;
            if case < 2 {
                assert!(ok.is_some());
                assert_eq!(*dst, vec![73; 85001])
            } else {
                assert!(ok.is_none())
            }
        };
        let remote = async {
            handshake(&mut b).await;
            let data = X::Data(vec![73; 85001]);
            let object = match case {
                0 => map([("command", name("DATA")), ("data", data)]),
                1 => map([("data", data), ("command", name("DATA"))]),
                2 => map([
                    ("data", data),
                    ("command", name("DATA")),
                    ("error", X::Bool(true)),
                ]),
                3 => map([("data", data), ("command", name("PUSH"))]),
                4 => map([("data", X::Data(vec![1; 24])), ("command", name("DATA"))]),
                _ => map([("data", data), ("command", name("DATA"))]),
            };
            let mut raw = message(1, map([]), 0);
            raw.extend(message(1, object, REPLY));
            if case == 5 {
                raw.truncate(raw.len() - 17)
            }
            for piece in raw.chunks(457) {
                frame(&mut b, 0, 3, piece).await
            }
            b.shutdown().await.unwrap();
        };
        tokio::join!(result, remote);
    }
}
struct Pattern {
    parts: Vec<Part>,
    read: usize,
    peak: usize,
}
impl Source for Pattern {
    fn parts(&self) -> Vec<Part> {
        self.parts.clone()
    }
    async fn start(&mut self, _: Part) -> Option<()> {
        Some(())
    }
    async fn read(&mut self, p: Part, _: usize, buf: &mut [u8]) -> Option<()> {
        self.read += buf.len();
        self.peak = self.peak.max(buf.len());
        buf.fill(37 + p.index as u8);
        Some(())
    }
}
#[tokio::test]
async fn late_ack_out_of_order_batch_and_large_body_with_credit() {
    let parts = [
        Part {
            index: 0,
            uti: "com.adobe.pdf",
            size: 17 * 1024 * 1024 + 81,
        },
        Part {
            index: 1,
            uti: "public.zip-archive",
            size: 73,
        },
    ];
    let mut pattern = Pattern {
        parts: parts.to_vec(),
        read: 0,
        peak: 0,
    };
    let (a, mut b) = duplex(262144);
    let remote = async {
        assert_eq!(
            handshake(&mut b).await.to_plist(),
            announce(&parts).unwrap().to_plist()
        );
        frame(&mut b, 4, 0, &[0, 4, 0, 0, 32, 0]).await;
        for i in [1, 0] {
            let p = parts[i];
            let tag = 134 + i as u64;
            for q in request(tag, p).chunks(11) {
                frame(&mut b, 0, 1, q).await
            }
            let (stream, msg) = packet(&mut b).await;
            assert_eq!(stream, 3);
            assert_eq!(msg, header(tag, p.size).unwrap());
            let mut left = p.size;
            while left != 0 {
                let (stream, chunk) = packet(&mut b).await;
                assert_eq!(stream, 3);
                assert!(chunk.iter().all(|v| *v == 37 + i as u8));
                left -= chunk.len();
                for ch in [0, 3] {
                    frame(&mut b, 8, ch, &(chunk.len() as u32).to_be_bytes()).await
                }
            }
            if !p.size.is_multiple_of(4) {
                assert_eq!(packet(&mut b).await.1, vec![0; 4 - p.size % 4]);
            }
        }
        frame(&mut b, 0, 3, &ack()).await
    };
    let (ok, _) = tokio::join!(serve(a, &mut pattern, || true), remote);
    assert!(ok.is_some());
    assert_eq!(pattern.read, parts[0].size + 73);
    assert!(pattern.peak <= 65536)
}
#[tokio::test]
async fn no_source_read_on_wrong_request_rejection_or_ack_only() {
    let p = Part {
        index: 0,
        uti: "com.adobe.pdf",
        size: 98,
    };
    for (stream, raw) in [
        (1, request(1, Part { index: 1, ..p })),
        (
            1,
            request(
                1,
                Part {
                    uti: "public.text",
                    ..p
                },
            ),
        ),
        (3, request(1, p)),
        (3, ack()),
        (
            3,
            message(
                1,
                map([("command", name("SET_REPLY")), ("success", X::Bool(false))]),
                REPLY,
            ),
        ),
    ] {
        let mut pattern = Pattern {
            parts: vec![p],
            read: 0,
            peak: 0,
        };
        let (a, mut b) = duplex(4096);
        let remote = async {
            handshake(&mut b).await;
            frame(&mut b, 0, stream, &raw).await;
            b.shutdown().await.unwrap();
        };
        let (ok, _) = tokio::join!(serve(a, &mut pattern, || true), remote);
        assert!(ok.is_none() && pattern.read == 0);
    }
}

#[tokio::test(start_paused = true)]
async fn single_rich_item_accepts_only_requested_types_in_any_order() {
    let parts = [
        Part {
            index: 0,
            uti: "public.html",
            size: 8,
        },
        Part {
            index: 0,
            uti: "public.rtf",
            size: 12,
        },
        Part {
            index: 0,
            uti: "public.utf8-plain-text",
            size: 4,
        },
    ];
    for order in [&[0usize][..], &[2, 1, 0], &[2, 0]] {
        let mut pattern = Pattern {
            parts: parts.to_vec(),
            read: 0,
            peak: 0,
        };
        let (a, mut b) = duplex(4096);
        let remote = async {
            assert_eq!(
                handshake(&mut b).await.to_plist(),
                announce(&parts).unwrap().to_plist()
            );
            for &i in order {
                let tag = i as u64 + 5;
                frame(&mut b, 0, 1, &request(tag, parts[i])).await;
                assert_eq!(
                    packet(&mut b).await,
                    (3, header(tag, parts[i].size).unwrap())
                );
                assert_eq!(packet(&mut b).await, (3, vec![37; parts[i].size]));
            }
            frame(&mut b, 0, 3, &ack()).await;
        };
        let (ok, _) = tokio::join!(serve(a, &mut pattern, || true), remote);
        assert!(ok.is_some());
        assert_eq!(
            pattern.read,
            order.iter().map(|i| parts[*i].size).sum::<usize>()
        );
    }
}
#[tokio::test(start_paused = true)]
async fn partial_file_batch_duplicate_request_and_stall_fail_closed() {
    let parts = [
        Part {
            index: 0,
            uti: "com.adobe.pdf",
            size: 32,
        },
        Part {
            index: 1,
            uti: "public.zip-archive",
            size: 4,
        },
    ];
    for mode in 0..4 {
        let mut pattern = Pattern {
            parts: parts.to_vec(),
            read: 0,
            peak: 0,
        };
        let (a, mut b) = duplex(4096);
        let remote = async {
            handshake(&mut b).await;
            frame(&mut b, 0, 1, &request(50, parts[0])).await;
            assert_eq!(packet(&mut b).await.1, header(50, 32).unwrap());
            assert_eq!(packet(&mut b).await.1, vec![37; 32]);
            match mode {
                0 => frame(&mut b, 0, 3, &ack()).await,
                1 => frame(&mut b, 0, 1, &request(51, parts[0])).await,
                2 => frame(&mut b, 0, 1, &request(50, parts[1])).await,
                _ => (),
            }
        };
        let (ok, _) = tokio::join!(serve(a, &mut pattern, || true), remote);
        assert!(ok.is_none() && pattern.read == 32);
    }
}

#[derive(Default)]
struct Counter {
    size: usize,
    seen: usize,
    peak: usize,
}
impl Sink for Counter {
    async fn begin(&mut self, len: usize) -> Option<()> {
        self.size = len;
        Some(())
    }
    async fn push(&mut self, b: &[u8]) -> Option<()> {
        if b.iter().any(|x| *x != 83) {
            return None;
        }
        self.peak = self.peak.max(b.len());
        self.seen += b.len();
        Some(())
    }
}
#[tokio::test]
async fn large_inbound_with_real_window_updates_and_abort() {
    let len = 19 * 1024 * 1024 + 1;
    for abort in [true, false] {
        let (a, mut b) = duplex(65536);
        let active = std::cell::Cell::new(true);
        let mut sink = Counter::default();
        let client = async {
            let mut f = Frames::start(a, map([("command", name("RESOLVE"))]))
                .await
                .unwrap();
            f.receive(None, &mut sink, || active.get()).await
        };
        let remote = async {
            handshake(&mut b).await;
            let head = header(1, len).unwrap();
            frame(&mut b, 0, 3, &head).await;
            let chunk = vec![83; 16384];
            let mut received = head.len();
            let mut remain = len;
            while remain > 0 {
                let n = remain.min(chunk.len());
                frame(&mut b, 0, 3, &chunk[..n]).await;
                remain -= n;
                received += n;
                if received >= 262144 {
                    for channel in [0, 3] {
                        let mut update = [0; 13];
                        b.read_exact(&mut update).await.unwrap();
                        assert_eq!(&update[..9], &[0, 0, 4, 8, 0, 0, 0, 0, channel]);
                        assert_eq!(
                            u32::from_be_bytes(update[9..].try_into().unwrap()) as usize,
                            received
                        );
                    }
                    received = 0;
                    if abort {
                        active.set(false);
                        b.shutdown().await.unwrap();
                        return;
                    }
                }
            }
            frame(&mut b, 0, 3, &[0; 3]).await;
        };
        let (ok, _) = tokio::join!(client, remote);
        assert_eq!(ok.is_some(), !abort);
        assert_eq!(sink.size, len);
        assert_eq!(sink.seen == len, !abort);
        assert!(sink.peak <= 16384 && sink.seen > 0)
    }
}

#[tokio::test(start_paused = true)]
async fn final_ack_must_match_the_set_not_another_message() {
    let p = Part {
        index: 0,
        uti: "public.html",
        size: 4,
    };
    for (stream, id, flag, success, expected) in [
        (3, 1, REPLY, true, true),
        (1, 1, REPLY, true, false),
        (3, 9, REPLY, true, false),
        (3, 1, REQUEST, true, false),
        (3, 1, REPLY | REQUEST, true, false),
        (3, 1, REPLY, false, false),
    ] {
        let mut src = Pattern {
            parts: vec![p],
            read: 0,
            peak: 0,
        };
        let (a, mut b) = duplex(4096);
        let remote = async {
            handshake(&mut b).await;
            frame(&mut b, 0, 1, &request(8, p)).await;
            packet(&mut b).await;
            assert_eq!(packet(&mut b).await.1.len(), p.size);
            frame(
                &mut b,
                0,
                stream,
                &message(
                    id,
                    map([
                        ("command", name("SET_REPLY")),
                        ("success", X::Bool(success)),
                    ]),
                    flag,
                ),
            )
            .await;
        };
        let (ok, _) = tokio::join!(serve(a, &mut src, || true), remote);
        assert_eq!(ok.is_some(), expected);
        assert_eq!(src.read, p.size);
    }
}
#[tokio::test(start_paused = true)]
async fn optional_format_only_accepts_clean_close_with_ack_and_body() {
    let parts = [
        Part {
            index: 0,
            uti: "public.html",
            size: 8,
        },
        Part {
            index: 0,
            uti: "public.utf8-plain-text",
            size: 4,
        },
    ];
    for i in 0..8 {
        let mut src = Pattern {
            parts: parts.to_vec(),
            read: 0,
            peak: 0,
        };
        let (a, mut b) = duplex(4096);
        let remote = async move {
            handshake(&mut b).await;
            if i != 1 {
                frame(&mut b, 0, 1, &request(7, parts[0])).await;
                packet(&mut b).await;
                packet(&mut b).await;
            }
            if i != 2 {
                frame(&mut b, 0, 3, &ack()).await;
            }
            match i {
                3 => b.write_all(&[0, 0, 4]).await.unwrap(),
                4 => frame(&mut b, 0, 1, &[0]).await,
                5 => frame(&mut b, 0, 1, &request(8, parts[0])).await,
                6 => {
                    b.write_all(&[0, 0, 4]).await.unwrap();
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                7 => frame(&mut b, 3, 3, &[0, 0, 0, 1]).await,
                _ => {}
            }
        };
        let (ok, _) = tokio::join!(serve(a, &mut src, || true), remote);
        assert_eq!(ok.is_some(), i == 0, "case {i}");
    }
}
