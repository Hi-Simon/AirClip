// SPDX-License-Identifier: GPL-2.0-only
// 插件与设备库使用同一张延时表，每个通道只启用一处时钟。
pub fn poll_delay(idle_ms: u64, factor: u64) -> u64 {
    let ms = match idle_ms {
        0..=3000 => 250,
        3001..=15000 => 500,
        15001..=60000 => 2000,
        _ => 5000,
    };
    (ms * factor.clamp(1, 4)).min(5000)
}
