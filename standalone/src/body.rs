// SPDX-License-Identifier: GPL-2.0-only
//! 共享传输契约。IO 失败、中断、撤销都不发布半份内容。
use std::{cell::Cell, time::Duration};
use tokio::time::timeout;
pub const CHUNK: usize = 65536;

thread_local! {static PROGRESS:Cell<u64>=const {Cell::new(0)};}
// 业务运行时为单线程，同一时刻只有一个前台请求。仅正文有真实进展时续期，防止固定总时长截断大文件。
pub fn progress() {
    PROGRESS.set(PROGRESS.get().wrapping_add(1))
}
pub async fn guarded<F: Future>(task: F) -> Option<F::Output> {
    let mut mark = PROGRESS.get();
    tokio::pin!(task);
    loop {
        match timeout(Duration::from_secs(18), &mut task).await {
            Ok(result) => return Some(result),
            Err(_) if mark != PROGRESS.get() => mark = PROGRESS.get(),
            Err(_) => return None,
        }
    }
}
pub trait Sink {
    async fn begin(&mut self, len: usize) -> Option<()>;
    async fn push(&mut self, chunk: &[u8]) -> Option<()>;
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Part {
    pub index: usize,
    pub uti: &'static str,
    pub size: usize,
}
pub trait Source {
    fn parts(&self) -> Vec<Part>;
    fn declared(&self, p: Part) -> Option<usize> {
        Some(p.size)
    }
    fn length(&self, p: Part) -> Option<usize> {
        Some(p.size)
    }
    async fn start(&mut self, part: Part) -> Option<()>;
    async fn read(&mut self, part: Part, at: usize, buf: &mut [u8]) -> Option<()>;
    async fn finish(&mut self, _part: Part) -> Option<()> {
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test(start_paused = true)]
    async fn ten_minute_flow_survives_but_stall_stops() {
        let start = tokio::time::Instant::now();
        let answer = guarded(async {
            for _ in 0..60 {
                tokio::time::sleep(Duration::from_secs(10)).await;
                progress()
            }
            5
        })
        .await;
        assert_eq!(answer, Some(5));
        assert_eq!(start.elapsed(), Duration::from_secs(600));
        let then = tokio::time::Instant::now();
        assert!(guarded(std::future::pending::<()>()).await.is_none());
        assert_eq!(then.elapsed(), Duration::from_secs(18))
    }
}
