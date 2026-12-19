// SPDX-License-Identifier: GPL-2.0-only
//! 传输与原生接力的授权模型互相独立。只处理新一代纯文本。
use crate::{Fault, Result};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;
use tokio::sync::Notify;
use tokio::time::timeout;
use zeroize::{Zeroize, Zeroizing};
#[path = "../../src/timing.rs"]
mod timing;

pub type Host = extern "C" fn(u32, *mut u8, u32) -> i32;
pub(crate) const CHECK: u32 = 1;
pub(crate) const READY: u32 = 2;
pub(crate) const RECEIVE: u32 = 3;
pub(crate) const SKIP: u32 = 4;
pub(crate) const TAKE: u32 = 5;
pub(crate) const LOCK: u32 = 6;
pub(crate) const WRITTEN: u32 = 7;
pub(crate) const CONFIRM: u32 = 8;
pub(crate) const BEFORE_READ: u32 = 9;
const REFRESH: u32 = 1;
const SEND: u32 = 2;
const STOP: u32 = 4;

#[derive(Default)]
pub struct Signals {
    flags: AtomicU32,
    stopping: AtomicBool,
    wake: Notify,
    stop: Notify,
}
impl Signals {
    pub(crate) fn request(&self, flags: u32) {
        if flags & STOP != 0 {
            // 回调可以在同一轮 poll 内发出停止。Notify 只负责唤醒，不能作为持久状态。
            self.stopping.store(true, Ordering::Release);
            self.stop.notify_one();
            self.wake.notify_one();
            return;
        }
        if !self.stopping() && flags & (REFRESH | SEND) != 0 {
            self.flags
                .fetch_or(flags & (REFRESH | SEND), Ordering::Release);
            self.wake.notify_one();
        }
    }
    fn stopping(&self) -> bool {
        self.stopping.load(Ordering::Acquire)
    }
    pub(crate) async fn cancelled(&self) {
        if !self.stopping() {
            self.stop.notified().await;
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Config {
    pub factor: u64,
    pub send: bool,
    pub receive: bool,
    pub limit: usize,
}
pub(crate) struct Snapshot {
    pub revision: i64,
    pub candidate: bool,
    pub text: Option<Zeroizing<String>>,
}

pub(crate) trait Phone {
    async fn unlocked(&mut self) -> Result<bool>;
    // None 要求只取变更编号，禁止解析历史正文。
    async fn read(&mut self, limit: Option<usize>) -> Result<Snapshot>;
    async fn write(&mut self, text: &str) -> Result<()>;
    async fn changed(&mut self);
}

fn signal(host: Host, event: u32) -> Result<()> {
    if host(event, std::ptr::null_mut(), 0) > 0 {
        Ok(())
    } else {
        Err(Fault::Denied)
    }
}

struct Sync {
    config: Config,
    host: Host,
    revision: Option<i64>,
    scratch: Zeroizing<Vec<u8>>,
}
impl Sync {
    fn new(config: Config, host: Host) -> Self {
        Self {
            config,
            host,
            revision: None,
            scratch: Zeroizing::new(Vec::new()),
        }
    }

    async fn available(&mut self, phone: &mut impl Phone) -> Result<bool> {
        signal(self.host, CHECK)?;
        if phone.unlocked().await? {
            return Ok(true);
        }
        if self.revision.take().is_some() {
            signal(self.host, LOCK)?;
        }
        Ok(false)
    }

    // 每次建立连接或解锁后先记住当前代次，两个方向均不补发旧内容。
    async fn step(&mut self, phone: &mut impl Phone, send: bool) -> Result<()> {
        if !self.available(phone).await? {
            return Ok(());
        }
        let meta = phone.read(None).await?;
        let mark = meta.revision;
        let Some(previous) = self.revision else {
            self.revision = Some(mark);
            return signal(self.host, READY);
        };
        if previous != mark {
            // 同时复制时不把一端的内容强行写到另一端。记录新的基线。
            if send || !self.config.receive || mark < previous || !meta.candidate {
                self.revision = Some(mark);
                return signal(self.host, SKIP);
            }
            if !self.available(phone).await? {
                return Ok(());
            }
            signal(self.host, BEFORE_READ)?;
            let mut fresh = phone.read(Some(self.config.limit)).await?;
            if fresh.revision != mark {
                return Ok(());
            } // 新一代由下一次事件处理
            if !self.available(phone).await? {
                return Ok(());
            }
            self.revision = Some(mark);
            if let Some(text) = fresh.text.as_mut().filter(|s| valid(s, self.config.limit)) {
                if (self.host)(RECEIVE, text.as_ptr().cast_mut(), text.len() as u32) <= 0 {
                    return Err(Fault::Denied);
                }
            } else {
                signal(self.host, SKIP)?;
            }
        } else if send && self.config.send {
            // 在实际发送时才向 Windows 宿主索取当前已获授权版本。
            if self.scratch.is_empty() {
                self.scratch.resize(self.config.limit, 0);
            }
            let n = (self.host)(TAKE, self.scratch.as_mut_ptr(), self.scratch.len() as u32);
            if n <= 0 {
                self.scratch.as_mut_slice().zeroize();
                return Ok(());
            }
            if n as usize > self.scratch.len() {
                self.scratch.as_mut_slice().zeroize();
                return Err(Fault::Denied);
            }
            let result = self.publish(phone, n as usize, mark).await;
            self.scratch[..n as usize].zeroize();
            result?;
        }
        Ok(())
    }

    async fn publish(&mut self, phone: &mut impl Phone, n: usize, expected: i64) -> Result<()> {
        if !self.available(phone).await? {
            return Ok(());
        }
        // 手机并无原子条件写接口，尽可能在最后一步重查两端版本。
        let mark = phone.read(None).await?.revision;
        if mark != expected {
            self.revision = Some(mark);
            return signal(self.host, SKIP);
        }
        let text = self
            .scratch
            .get(..n)
            .and_then(|b| std::str::from_utf8(b).ok())
            .filter(|t| valid(t, self.config.limit))
            .ok_or(Fault::Denied)?;
        if (self.host)(CONFIRM, std::ptr::null_mut(), 0) <= 0 {
            return Ok(());
        }
        phone.write(text).await?;
        // 先核对新一代的元数据。只发送时禁止请求正文，双向模式再逐字验证。
        if !phone.unlocked().await? {
            self.revision = None;
            return signal(self.host, LOCK);
        }
        signal(self.host, CHECK)?;
        let check = phone.read(None).await?;
        if check.revision <= expected || !check.candidate {
            return Err(Fault::Incompatible);
        }
        if self.config.receive {
            signal(self.host, CHECK)?;
            if !phone.unlocked().await? {
                self.revision = None;
                return signal(self.host, LOCK);
            }
            signal(self.host, BEFORE_READ)?;
            let copy = phone.read(Some(self.config.limit)).await?;
            if copy.revision != check.revision
                || copy.text.as_deref().map(String::as_str) != Some(text)
            {
                return Err(Fault::Incompatible);
            }
        }
        self.revision = Some(check.revision);
        signal(self.host, WRITTEN)
    }
}

pub(crate) fn valid(text: &str, limit: usize) -> bool {
    !text.is_empty() && text.len() <= limit && !text.contains('\0')
}

pub(crate) async fn run(
    phone: &mut impl Phone,
    state: &Signals,
    config: Config,
    host: Host,
) -> Result<()> {
    let mut sync = Sync::new(config, host);
    let mut last_change = tokio::time::Instant::now();
    let mut notify_wake = false;
    let mut repeats = 0u32;
    let mut recent_notice = None;
    loop {
        if state.stopping() {
            return Ok(());
        }
        let flags = state.flags.swap(0, Ordering::AcqRel);
        let previous = sync.revision;
        let started = tokio::time::Instant::now();
        timeout(Duration::from_secs(6), sync.step(phone, flags & SEND != 0))
            .await
            .map_err(|_| Fault::Expired)??;
        // 不把已经关闭的宿主再次调用成“授权拒绝”。本轮真实错误在上方原样返回。
        if state.stopping() {
            return Ok(());
        }
        if previous != sync.revision {
            last_change = tokio::time::Instant::now();
            if sync.revision.is_none() || previous.is_none() {
                recent_notice = None;
            } else if notify_wake && flags & SEND == 0 {
                recent_notice = Some(last_change);
            } else if flags & SEND == 0 {
                // 定时复查捕获了漏报，立即恢复原来较快的节奏。
                recent_notice = None;
            }
            repeats = 0;
        } else if notify_wake {
            repeats = repeats.saturating_add(1).min(5);
        }
        notify_wake = false;
        let mut delay = if sync.revision.is_some() && config.receive {
            timing::poll_delay(last_change.elapsed().as_millis() as u64, config.factor)
        } else {
            5000
        };
        // 收到过真实变化时延长兜底间隔。通知无变化时合并突发唤醒，用户实际复制不额外等待。
        if recent_notice.is_some_and(|time| time.elapsed() < Duration::from_secs(15)) {
            delay = delay.max(750);
        }
        let timer = tokio::time::sleep(Duration::from_millis(delay));
        tokio::pin!(timer);
        loop {
            tokio::select! {
                biased;
                _ = state.wake.notified()=>{
                    // 只处理未消费的标志。旧 Notify 许可不能再触发一次元数据拉取。
                    if state.stopping(){return Ok(());}
                    if state.flags.load(Ordering::Acquire)!=0 {break;}
                },
                _ = phone.changed()=>{
                    notify_wake=true;
                    let earliest=started+Duration::from_millis((10u64<<repeats).min(250));
                    if repeats>0 && earliest>tokio::time::Instant::now(){
                        tokio::select! {
                            _=state.wake.notified()=>(),
                            _=tokio::time::sleep_until(earliest)=>()
                        }
                    }
                    break;
                },
                _ = &mut timer=>break
            }
        }
    }
}

#[cfg(test)]
#[path = "session/tests.rs"]
mod tests;
