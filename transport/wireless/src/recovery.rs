// SPDX-License-Identifier: GPL-2.0-only
use crate::{Fault, Result, binding::Scope, device::State, endpoint, receipt::Receipt};
use std::time::Duration;
use tokio::time::{sleep, timeout};
const PENDING: Fault = Fault::RecoveryPending;

fn clean(state: State, mounted: bool, service: bool) -> bool {
    state == State::Absent && !mounted && !service
}
async fn verified_release(
    record: Receipt,
    live: Option<Receipt>,
    selected: Option<Scope>,
    allowed: &impl Fn() -> bool,
) -> Result<()> {
    let check = || if allowed() { Ok(()) } else { Err(PENDING) };
    check()?;
    let scope = match selected {
        Some(s) => s,
        None => Scope::local(record.interface, None)?,
    };
    // 旧回执继续限定原接口。新版仅在用户已批准的网络上，核对同一配对和同一已加载映像。
    let rights = || record.release_rights(scope, live, selected.is_some());
    let removable = rights()?;
    // 开始清理时手机可能正在锁屏。短暂等待用户解锁，不重复提交卸载命令。
    let mut attempts = 0;
    let mut phone = loop {
        check()?;
        match endpoint::open(scope).await {
            Err(Fault::Locked | Fault::Offline | Fault::Disconnected) if attempts < 2 => {
                attempts += 1;
                sleep(Duration::from_secs(3)).await;
            }
            other => break other?,
        }
    };
    record.validate()?;
    match phone
        .owned_image(record.personal)
        .await
        .map_err(|_| PENDING)?
    {
        State::TrialVersion => {
            scope.current()?;
            record.validate()?;
            if !removable || !rights()? {
                return Err(PENDING);
            }
            check()?;
            scope.record()?;
            phone
                .remove_owned(record.personal, || {
                    if !allowed()
                        || rights() != Ok(true)
                        || record.validate().is_err()
                        || scope.record().is_err()
                    {
                        return Err("已撤销映像清理许可");
                    }
                    Ok(())
                })
                .await
                .map_err(|_| PENDING)?;
        }
        State::OtherVersion => return Err(PENDING),
        State::Absent => (),
    }
    phone.close().await;
    for round in 0..4 {
        // 第一轮无需再等固定的一秒，确认期间仍使用全新受信任连接。
        if round > 0 {
            sleep(Duration::from_millis(900)).await;
        }
        check()?;
        let mut check = endpoint::open(scope).await?;
        let done = clean(
            check
                .owned_image(record.personal)
                .await
                .map_err(|_| PENDING)?,
            check.mounted().await.map_err(|_| PENDING)?,
            check.board_visible(),
        );
        check.close().await;
        if done {
            scope.current()?;
            if !allowed() {
                return Err(PENDING);
            }
            return record.clear();
        }
    }
    Err(PENDING)
}
async fn while_allowed(
    allowed: impl Fn() -> bool,
    operation: impl std::future::Future<Output = Result<()>>,
) -> Result<()> {
    // 只在处理回执的短窗口内复查。中途退出时保留原回执，下一次由独立连接核实。
    if !allowed() {
        return Err(PENDING);
    }
    tokio::select! {
        biased;
        _=async {loop {
            sleep(Duration::from_millis(500)).await;
            if !allowed(){break;}
        }}=>Err(PENDING),
        result=timeout(Duration::from_secs(68),operation)=>result.unwrap_or(Err(PENDING)).map_err(|_|PENDING),
    }
}
pub fn cleanup() -> Result<()> {
    finish(None)
}
pub fn finish(live: Option<Receipt>) -> Result<()> {
    finish_when(live, || true)
}
pub fn finish_when(live: Option<Receipt>, allowed: impl Fn() -> bool) -> Result<()> {
    finish_on(live, None, allowed)
}
pub(crate) fn finish_on(
    live: Option<Receipt>,
    selected: Option<Scope>,
    allowed: impl Fn() -> bool,
) -> Result<()> {
    let record = Receipt::read()?;
    if live.is_some_and(|v| v != record) {
        return Err(PENDING);
    }
    // 独立运行时使上次同步时的通知订阅、连接和缓冲区先被释放。
    crate::abi::runtime()?.block_on(async {
        while_allowed(&allowed, verified_release(record, live, selected, &allowed)).await
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(start_paused = true)]
    async fn recovery_keeps_receipt_when_approval_changes() {
        let t = tokio::time::Instant::now();
        let long = async {
            sleep(Duration::from_secs(30)).await;
            Ok(())
        };
        assert_eq!(
            while_allowed(|| t.elapsed() < Duration::from_millis(700), long).await,
            Err(PENDING)
        );
        assert_eq!(t.elapsed(), Duration::from_secs(1));
        assert_eq!(while_allowed(|| true, async { Ok(()) }).await, Ok(()));
    }
    #[test]
    fn full_recovery_means_absent_unmounted_and_service_gone() {
        for state in [State::Absent, State::TrialVersion, State::OtherVersion] {
            for mounted in [false, true] {
                for service in [false, true] {
                    assert_eq!(
                        clean(state, mounted, service),
                        matches!((state, mounted, service), (State::Absent, false, false))
                    );
                }
            }
        }
    }
}
