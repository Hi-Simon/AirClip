// SPDX-License-Identifier: GPL-2.0-only
//! 独立版的映像寿命与剪贴板会话分离。正常恢复只查询手机，绝不发卸载命令。
use super::{Exclusive, Fault, Lan, Receipt, Result, Scope, check, device, recovery, vault};
use crate::{device::State, endpoint::Connected};
use std::time::Duration;

#[derive(Debug, PartialEq, Eq)]
enum Finding {
    Reuse,
    ConfirmPersonal,
    Missing,
}

// 单独看不到剪贴板服务可能只是锁屏或服务尚未发布。只有三项都为空才算消失。
fn classify(
    state: State,
    mounted: bool,
    visible: bool,
    confirmed: bool,
    personal: bool,
) -> Result<Finding> {
    match state {
        State::OtherVersion => Err(Fault::ExistingImage),
        State::Absent if !mounted && !visible => Ok(Finding::Missing),
        State::TrialVersion if mounted && confirmed => Ok(Finding::Reuse),
        // 进程可能在手机确认后、更新本地记录前退出。只有相同个性化签名才可补确认。
        State::TrialVersion if mounted && personal && visible => Ok(Finding::ConfirmPersonal),
        State::TrialVersion if mounted && !personal => Err(Fault::RecoveryPending),
        _ => Err(Fault::ClipboardMissing),
    }
}

// 每次观察都重新建连。短暂空清单、第二次锁屏或授权变化均不得丢掉记录。
async fn recheck<T, F: Future<Output = Result<Option<T>>>>(
    mut inspect: impl FnMut() -> F,
    forget_stale: impl FnOnce() -> Result<()>,
) -> Result<Option<T>> {
    if let Some(value) = inspect().await? {
        return Ok(Some(value));
    }
    tokio::time::sleep(Duration::from_millis(900)).await;
    if let Some(value) = inspect().await? {
        return Ok(Some(value));
    }
    forget_stale()?;
    Ok(None)
}

async fn inspect_image(phone: &mut Connected, proof: Receipt, confirmed: bool) -> Result<Finding> {
    let installed = phone
        .owned_image(proof.personal)
        .await
        .map_err(|_| Fault::Disconnected)?;
    if installed == State::OtherVersion {
        return Err(Fault::ExistingImage);
    }
    let mounted = phone.mounted().await.map_err(|_| Fault::Disconnected)?;
    classify(
        installed,
        mounted,
        phone.board_visible(),
        confirmed,
        proof.personal.is_some(),
    )
}

pub(super) async fn verify_fresh(phone: &mut Connected, proof: Receipt) -> Result<()> {
    match inspect_image(phone, proof, true).await? {
        Finding::Reuse => Ok(()),
        Finding::Missing => Err(Fault::SessionSpent),
        Finding::ConfirmPersonal => Err(Fault::RecoveryPending),
    }
}

pub(super) async fn resume(
    scope: Scope,
    expected: Option<Receipt>,
) -> Result<Option<(Receipt, Connected)>> {
    let proof = Receipt::read()?;
    if expected.is_some_and(|record| record != proof) {
        return Err(Fault::RecoveryPending);
    }
    if !proof.desktop_owner(scope) {
        return Err(Fault::WrongPhone);
    }
    let confirmed = proof.reusable(scope, true);
    let inspect = || async {
        check()?;
        scope.record()?;
        proof.validate()?;
        let mut phone = device::open(scope).await?;
        let finding = inspect_image(&mut phone, proof, confirmed).await?;
        check()?;
        scope.record()?;
        proof.validate()?;
        match finding {
            Finding::Reuse => Ok(Some((proof, phone))),
            Finding::ConfirmPersonal => Ok(Some((proof.confirm()?, phone))),
            Finding::Missing => {
                phone.close().await;
                Ok(None)
            }
        }
    };
    recheck(inspect, || {
        // 仅丢弃已失效的本机回执，交给原加载流程重新识别设备与 iOS。
        check()?;
        scope.record()?;
        proof.clear()
    })
    .await
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Release {
    Unpair,
    Uninstall,
}

// 只供显式解除配对和卸载调用。退出、暂停、更改网络与更新程序均不使用本函数。
// 在两个独占锁内验证配对与已确认回执，再由 recovery 对手机上的实际映像执行二次校验。
pub(crate) fn release(reason: Release, lan: Option<Lan>, allowed: impl Fn() -> bool) -> Result<()> {
    if !allowed() {
        return Err(Fault::Denied);
    }
    let _lock = Exclusive::take()?;
    let _lease = crate::lease::acquire().ok_or(Fault::InUse)?;
    release_locked(reason, &allowed, |proof| {
        let lan = lan.ok_or(Fault::WirelessBinding)?;
        let scope = Scope::local(lan.index, None)?;
        if scope.lan != lan || !proof.desktop_owner(scope) || !allowed() {
            return Err(Fault::Denied);
        }
        // 归属确认后仍要通过手机的实时核验。预留回执只能核实手机已经自行清理。
        let live = proof.reusable(scope, true).then_some(proof);
        recovery::finish_on(live, Some(scope), &allowed)
    })
}

fn release_locked(
    reason: Release,
    allowed: impl Fn() -> bool,
    verify: impl FnOnce(Receipt) -> Result<()>,
) -> Result<()> {
    let needs_check = Receipt::vacant().is_err();
    if !needs_check && reason == Release::Uninstall {
        return Ok(());
    }
    let identity = || {
        vault::Record::load()
            .map(|r| (r.phone, r.key.e_public_key.to_bytes()))
            .map_err(|_| Fault::Trust)
    };
    let initial = identity()?;
    if !allowed() {
        return Err(Fault::Denied);
    }
    if needs_check {
        verify(Receipt::read()?)?;
    }
    // 清理失败或配对中途被替换时，绝不删除可用于再次核实的本地身份。
    Receipt::vacant()?;
    if identity()? != initial || !allowed() {
        return Err(Fault::Denied);
    }
    if reason == Release::Unpair {
        std::fs::remove_file(vault::path().map_err(|_| Fault::Trust)?).map_err(|_| Fault::Trust)?;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn offline_release_checks(scope: Scope) {
    use crate::vault;
    let pair = vault::tests::sample();
    pair.save().unwrap();
    let path = vault::path().unwrap();
    let saved = std::fs::read(&path).unwrap();
    let ready = || {
        Receipt::reserve_for(scope, None, true)
            .unwrap()
            .confirm()
            .unwrap()
    };
    let first = ready();
    let yes = || true;
    assert_eq!(
        release_locked(Release::Unpair, yes, |_| Err(Fault::Locked)),
        Err(Fault::Locked)
    );
    assert!(release_locked(Release::Unpair, || false, |_| panic!()).is_err());
    assert!(release_locked(Release::Unpair, yes, |_| Ok(())).is_err());
    assert!(first.validate().is_ok());
    assert_eq!(std::fs::read(&path).unwrap(), saved);
    release_locked(Release::Uninstall, yes, Receipt::clear).unwrap();
    assert!(Receipt::vacant().is_ok());
    assert_eq!(std::fs::read(&path).unwrap(), saved);
    release_locked(Release::Uninstall, yes, |_| panic!()).unwrap();
    ready();
    assert!(
        release_locked(Release::Unpair, yes, |proof| {
            proof.clear()?;
            std::fs::remove_file(&path).unwrap();
            vault::tests::sample().save().unwrap();
            Ok(())
        })
        .is_err()
    );
    assert!(vault::Record::load().is_ok());
    ready();
    release_locked(Release::Unpair, yes, Receipt::clear).unwrap();
    assert!(Receipt::vacant().is_ok() && vault::vacant().is_ok());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn absence_must_be_confirmed_by_an_independent_observation() {
        for (steps, expected, discard) in [
            (vec![Ok(Some(7))], Ok(Some(7)), false),
            (vec![Ok(None), Ok(Some(8))], Ok(Some(8)), false),
            (
                vec![Ok(None), Err(Fault::Locked)],
                Err(Fault::Locked),
                false,
            ),
            (
                vec![Err(Fault::Disconnected)],
                Err(Fault::Disconnected),
                false,
            ),
            (vec![Ok(None), Ok(None)], Ok(None), true),
        ] {
            let t = tokio::time::Instant::now();
            let count = steps.len();
            let mut steps = steps.into_iter();
            let mut cleared = false;
            let result = recheck(
                || std::future::ready(steps.next().unwrap()),
                || {
                    cleared = true;
                    Ok(())
                },
            )
            .await;
            assert_eq!(result, expected);
            assert_eq!(cleared, discard);
            assert_eq!(steps.len(), 0);
            assert_eq!(t.elapsed().as_millis(), if count == 2 { 900 } else { 0 });
        }
        assert_eq!(
            recheck(|| std::future::ready(Ok(None::<u8>)), || Err(Fault::Denied)).await,
            Err(Fault::Denied)
        );
    }

    #[test]
    fn missing_requires_all_three_absence_signals() {
        for mounted in [false, true] {
            for visible in [false, true] {
                let observation = classify(State::Absent, mounted, visible, true, true);
                assert_eq!(observation == Ok(Finding::Missing), !mounted && !visible);
                assert_eq!(
                    classify(State::OtherVersion, mounted, visible, true, true),
                    Err(Fault::ExistingImage)
                );
            }
        }
    }

    #[test]
    fn preserve_confirmed_and_never_claim_ambiguous_uploads() {
        for personal in [false, true] {
            assert_eq!(
                classify(State::TrialVersion, true, true, true, personal),
                Ok(Finding::Reuse)
            );
            assert!(classify(State::TrialVersion, false, true, true, personal).is_err());
            assert!(classify(State::TrialVersion, true, false, false, personal).is_err());
        }
        assert_eq!(
            classify(State::TrialVersion, true, true, false, true),
            Ok(Finding::ConfirmPersonal)
        );
        assert_eq!(
            classify(State::TrialVersion, true, true, false, false),
            Err(Fault::RecoveryPending)
        );
    }
}
