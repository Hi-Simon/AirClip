// SPDX-License-Identifier: GPL-2.0-only
//! 只在消费者取用时打开一次有读入预算的剪贴板连接。关闭或超额不影响常驻会话。
use crate::{
    endpoint::Connected,
    media::{self, Format, Offer},
    pixels::{Bytes, MAX_WIRE},
};
use idevice::{
    IdeviceSocket, ReadWrite, RsdService,
    core_device::{
        DataInclusionPolicy as Policy, GENERAL_PASTEBOARD as GENERAL, PasteboardPayload as Payload,
        PasteboardServiceClient as Board,
    },
    provider::RsdProvider,
};
use std::{
    io,
    pin::Pin,
    task::{Context, Poll},
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, ReadBuf, Take};
use zeroize::Zeroize;

#[derive(Debug)]
struct Bounded<R>(Take<R>);
impl<R: ReadWrite> AsyncRead for Bounded<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        b: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, b)
    }
}
impl<R: ReadWrite> AsyncWrite for Bounded<R> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(self.0.get_mut()).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(self.0.get_mut()).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(self.0.get_mut()).poll_shutdown(cx)
    }
}

// HTTP/2 头、握手、窗口更新和两次元数据所用预算，超过即结束这条临时连接。
const OVERHEAD: usize = 128 * 1024;
pub(crate) async fn open(s: &mut Connected, cap: usize) -> Option<Board<IdeviceSocket>> {
    if cap == 0 || cap > crate::resource::DATA {
        return None;
    }
    let entry = s
        .rsd
        .services
        .get(Board::<IdeviceSocket>::rsd_service_name().as_ref())?;
    if !entry.uses_remote_xpc
        || !entry
            .features
            .as_ref()?
            .iter()
            .any(|v| v == "com.apple.coredevice.feature.pasteboard")
    {
        return None;
    }
    let io = s.net.connect_to_service_port(entry.port).await.ok()?;
    let limited = Bounded(io.take((cap + cap / 128 + OVERHEAD) as u64));
    Board::<IdeviceSocket>::from_stream(Box::new(limited))
        .await
        .ok()
}
pub(crate) async fn describe<T: ReadWrite>(b: &mut Board<T>) -> Option<Offer> {
    let mut s = b.get_with_policy(GENERAL, Policy::AllPromised).await.ok()?;
    let offer = media::inspect(&s);
    for item in &mut s.items {
        for d in &mut item.data {
            if let Payload::Inline(v) = &mut d.payload {
                v.zeroize()
            }
        }
    }
    offer
}

pub(crate) async fn fetch<T: ReadWrite>(
    b: &mut Board<T>,
    offer: Offer,
    allowed: impl Fn() -> bool,
) -> Option<Bytes> {
    if offer.format != Format::NotesPng
        || offer.size.is_some()
        || !allowed()
        || describe(b).await? != offer
        || !allowed()
    {
        return None;
    }
    let mut reply = b.resolve_raw(GENERAL, 0, Format::Png.uti()).await.ok()?;
    let dict = reply.as_dictionary_mut()?;
    let plist::Value::Data(body) = dict.remove("data")? else {
        return None;
    };
    let content = Bytes::new(body);
    if dict.get("command").and_then(plist::Value::as_string) != Some("DATA")
        || ["error", "errorCode", "cferr"].iter().any(|k| {
            dict.get(k)
                .is_some_and(|x| x.as_signed_integer() != Some(0) && x.as_boolean() != Some(false))
        })
        || content.len() > MAX_WIRE
        || !content.starts_with(b"\x89PNG\r\n\x1a\n")
    {
        return None;
    }
    allowed().then_some(content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncWriteExt, duplex};
    #[tokio::test]
    async fn budget_stops_reads_at_the_limit_but_keeps_requests_writable() {
        let (a, mut b) = duplex(40);
        let mut client = Bounded(a.take(7));
        b.write_all(b"12345678").await.unwrap();
        let mut buf = Vec::new();
        client.read_to_end(&mut buf).await.unwrap();
        assert_eq!(buf.as_slice(), b"1234567");
        client.write_all(b"a").await.unwrap();
        assert_eq!(b.read_u8().await.unwrap(), b'a');
    }
}
