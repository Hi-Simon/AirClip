// SPDX-License-Identifier: GPL-2.0-only
use crate::{
    Check, Fault, Result,
    binding::Scope,
    device::{self, Session},
    link,
    vault::fingerprint,
};
use idevice::{
    RsdService, lockdown::LockdownClient, mobile_image_mounter::ImageMounter,
    provider::RsdProvider, rsd::RsdHandshake,
};
use tokio::time::{Duration, timeout};

pub struct Endpoint {
    _control: link::Control,
    pub scope: Scope,
}
impl Endpoint {
    pub async fn mounter(
        &self,
        _lock: &mut LockdownClient,
        net: &mut impl RsdProvider,
        rsd: &mut RsdHandshake,
    ) -> Check<ImageMounter> {
        self.scope.current().map_err(|_| "无线接口已切换")?;
        ImageMounter::connect_rsd(net, rsd)
            .await
            .map_err(|_| "无线挂载状态不可用")
    }
    pub async fn finish(&self, _lock: &mut LockdownClient) {}
}
pub type Connected = Session<idevice::tcp::handle::AdapterHandle>;
pub async fn open(scope: Scope) -> Result<Connected> {
    let mut record = scope.record()?;
    let mut link = link::connect(scope.lan, &mut record)
        .await
        .map_err(|_| Fault::Offline)?;
    timeout(Duration::from_secs(10), async {
        let mut lock = link::lock(&mut link)
            .await
            .map_err(|_| Fault::Disconnected)?;
        if !unlocked(&mut lock).await? {
            return Err(Fault::Locked);
        }
        if !device::developer_enabled(&mut lock)
            .await
            .map_err(|_| Fault::Disconnected)?
        {
            return Err(Fault::Incompatible);
        }
        let id = lock
            .get_value(Some("UniqueDeviceID"), None)
            .await
            .map_err(|_| Fault::Disconnected)?;
        if id.as_string().and_then(|id| fingerprint(id).ok()) != Some(record.phone) {
            return Err(Fault::WrongPhone);
        }
        scope.current()?;
        Ok(Session {
            phone: record.phone,
            link: Endpoint {
                _control: link.control,
                scope,
            },
            lock,
            net: link.net,
            rsd: link.rsd,
        })
    })
    .await
    .map_err(|_| Fault::Expired)?
}
pub async fn unlocked(lock: &mut LockdownClient) -> Result<bool> {
    lock.get_value(Some("PasswordProtected"), None)
        .await
        .map_err(|_| Fault::Disconnected)?
        .as_boolean()
        .map(|protected| !protected)
        .ok_or(Fault::LockUnknown)
}
