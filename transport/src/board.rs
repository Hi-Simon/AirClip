// SPDX-License-Identifier: GPL-2.0-only
//! 共用系统剪贴板解析和通知。由使用方提供已经授权并核实身份的服务连接。
use crate::{
    Fault, Result,
    session::{Snapshot, valid},
};
use idevice::{
    IdeviceSocket, RsdService,
    core_device::{
        DataInclusionPolicy as Policy, GENERAL_PASTEBOARD, PasteboardPayload,
        PasteboardServiceClient, PasteboardSnapshot,
    },
    notification_proxy::RemoteNotificationProxyClient,
    provider::RsdProvider,
    rsd::RsdHandshake,
};
use std::time::Duration;
use tokio::sync::mpsc;
use zeroize::{Zeroize, Zeroizing};

pub(crate) type Board = PasteboardServiceClient<IdeviceSocket>;
type Notifications = RemoteNotificationProxyClient<IdeviceSocket>;

pub(crate) async fn subscribe(
    net: &mut impl RsdProvider,
    rsd: &mut RsdHandshake,
) -> mpsc::Receiver<()> {
    let (tx, rx) = mpsc::channel(1);
    let subscribe = async {
        let mut service = Notifications::connect_rsd(net, rsd).await.ok()?;
        service
            .observe_notifications(&[
                "com.apple.pasteboard.notify.changed",
                "com.apple.springboard.lockstate",
            ])
            .await
            .ok()?;
        Some(service)
    };
    if let Ok(Some(mut service)) = tokio::time::timeout(Duration::from_secs(2), subscribe).await {
        // 独立任务完整读取通知帧。计时器到期不会中断一次 RemoteXPC 读取。
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    _ = tx.closed() => break,
                    update = service.receive_notification() => {
                        if update.is_err() {break;}
                        let _ = tx.try_send(());
                    }
                }
            }
        });
    }
    rx
}

fn plain(uti: &str) -> bool {
    matches!(
        uti,
        "public.utf8-plain-text" | "public.plain-text" | "public.text"
    )
}
pub(crate) fn unpack(
    mut data: PasteboardSnapshot,
    limit: Option<usize>,
    bound: usize,
) -> Result<Snapshot> {
    let mut text = None;
    // 只接受单项、纯文本、UTF-8。带密码、私密、文件、富格式或未知类型时整项跳过。
    let mut candidate = matches!(data.items.as_slice(),[item] if
    item.index==0 && !item.types.is_empty() && item.types.len()<=3 && item.data.len()<=3
    && item.types.iter().all(|t| plain(t))
    && item.data.iter().all(|e| plain(&e.uti) && item.types.contains(&e.uti) && match &e.payload {
        PasteboardPayload::Inline(b)=>b.len()<=bound,
        PasteboardPayload::Promised{size:Some(size)}=>*size>=0 && *size as usize<=bound,
        PasteboardPayload::Promised{size:None}=>true,
        PasteboardPayload::Error(_)=>false,
    }));
    if candidate
        && let Some(max) = limit
        && let [item] = data.items.as_slice()
    {
        for e in &item.data {
            if let PasteboardPayload::Inline(bytes) = &e.payload {
                let Ok(s) = std::str::from_utf8(bytes) else {
                    candidate = false;
                    break;
                };
                if !valid(s, max)
                    || text
                        .as_ref()
                        .is_some_and(|t: &Zeroizing<String>| t.as_str() != s)
                {
                    candidate = false;
                    break;
                }
                text.get_or_insert_with(|| Zeroizing::new(s.to_string()));
            }
        }
        if !candidate {
            text = None;
        }
    }
    for entry in data.items.iter_mut().flat_map(|i| &mut i.data) {
        match &mut entry.payload {
            PasteboardPayload::Inline(b) => b.zeroize(),
            PasteboardPayload::Error(e) => e.zeroize(),
            _ => {}
        }
    }
    if data
        .pasteboard_name
        .as_deref()
        .is_some_and(|name| name != GENERAL_PASTEBOARD)
    {
        return Err(Fault::Incompatible);
    }
    let revision = data
        .change_count
        .filter(|n| *n >= 0)
        .ok_or(Fault::Incompatible)?;
    Ok(Snapshot {
        revision,
        candidate,
        text,
    })
}

pub(crate) async fn pull(
    board: &mut Board,
    limit: Option<usize>,
    bound: usize,
) -> Result<Snapshot> {
    let policy = match limit {
        None => Policy::AllPromised,
        Some(n) => Policy::Threshold((n + 1) as i64),
    };
    let data = board
        .get_with_policy(GENERAL_PASTEBOARD, policy)
        .await
        .map_err(|_| Fault::Disconnected)?;
    unpack(data, limit, bound)
}
