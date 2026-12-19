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
    allowed: &impl Fn() -> bool,
) -> Result<()> {
    let check = || if allowed() { Ok(()) } else { Err(PENDING) };
    check()?;
    let scope = Scope::local(record.interface, None)?;
    // 长期会话仅在本次挂载的回执、原接口、设备与网络绑定全部一致时允许正常结束。
    let own = record.owned_by(live, scope.digest);
    let removable = record.may_remove(scope)? || own;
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
            if !removable || !(record.may_remove(scope)? || own) {
                return Err(PENDING);
            }
            check()?;
            scope.record()?;
            phone
                .remove_owned(record.personal, || {
                    if !allowed() || record.validate().is_err() || scope.record().is_err() {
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
    for _ in 0..4 {
        sleep(Duration::from_millis(950)).await;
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
pub fn cleanup() -> Result<()> {
    finish(None)
}
pub fn finish(live: Option<Receipt>) -> Result<()> {
    finish_when(live, || true)
}
pub fn finish_when(live: Option<Receipt>, allowed: impl Fn() -> bool) -> Result<()> {
    let record = Receipt::read()?;
    if live.is_some_and(|v| v != record) {
        return Err(PENDING);
    }
    // 独立运行时使上次同步时的通知订阅、连接和缓冲区先被释放。
    crate::abi::runtime()?.block_on(async {
        timeout(
            Duration::from_secs(68),
            verified_release(record, live, &allowed),
        )
        .await
        .map_err(|_| PENDING)?
        .map_err(|_| PENDING)
    })
}
#[cfg(test)]
mod tests {
    use super::*;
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
