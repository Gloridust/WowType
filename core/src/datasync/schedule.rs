//! 定时同步的纯计算：到期时间、抖动、失败退避和启动补算。
//!
//! 这里只做毫秒数运算，不读时钟、不起定时器；调用方传入 `now_ms` 和抖动值，
//! 方便测试。

use crate::datasync::state::SyncState;

/// 正常同步周期。
pub const PERIOD_HOURS: u32 = 12;
/// 抖动上限：最多推迟 30 分钟，避免多台设备同一时刻撞车。
pub const JITTER_MAX_MS: u64 = 30 * 60 * 1000;

const PERIOD_MS: u64 = PERIOD_HOURS as u64 * 60 * 60 * 1000;
/// 失败后的第一档退避。
const BACKOFF_BASE_MS: u64 = 30 * 60 * 1000;

/// 下一次到期时间（epoch 毫秒）。
///
/// 正常成功后的周期是 12 小时，再加调用方给的 0–30 分钟抖动。连续失败时按
/// 30 分钟、1 小时、2 小时…… 翻倍退避，最多退到 12 小时（与正常周期相同），
/// 抖动不参与失败退避。
pub fn next_due(now_ms: u64, failures: u32, jitter_ms: u64) -> u64 {
    if failures == 0 {
        return now_ms.saturating_add(PERIOD_MS).saturating_add(jitter_ms);
    }
    // failures - 1 作为 2 的指数；指数大到一定值后结果必然超过 12 小时，
    // 先截断避免移位溢出。
    let shift = failures - 1;
    let delay = if shift >= 32 {
        PERIOD_MS
    } else {
        BACKOFF_BASE_MS.saturating_mul(1u64 << shift).min(PERIOD_MS)
    };
    now_ms.saturating_add(delay)
}

/// 周期定时是否到期。`next_due_ms == 0` 表示还没排过（新配置的设备），
/// 第一次定时 tick 就该同步。
pub fn is_due(state: &SyncState, now_ms: u64) -> bool {
    state.auto_sync && (state.next_due_ms == 0 || now_ms >= state.next_due_ms)
}

/// 启动时是否需要补一次同步：从没成功过，或上次成功已经超过 12 小时。
pub fn startup_due(state: &SyncState, now_ms: u64) -> bool {
    state.auto_sync
        && (state.last_success_ms == 0 || now_ms >= state.last_success_ms.saturating_add(PERIOD_MS))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn periods_and_backoff() {
        let h = 3600_000;
        assert_eq!(next_due(1000, 0, 0), 1000 + 12 * h);
        assert_eq!(next_due(1000, 0, 30 * 60_000), 1000 + 12 * h + 30 * 60_000);
        assert_eq!(next_due(1000, 1, 0), 1000 + 30 * 60_000);
        assert_eq!(next_due(1000, 2, 0), 1000 + 60 * 60_000);
        assert_eq!(next_due(1000, 10, 0), 1000 + 12 * h);
    }

    #[test]
    fn backoff_doubles_each_failure_and_caps_at_period() {
        let h = 3600_000;
        let steps = [
            (1, 30 * 60_000),
            (2, 60 * 60_000),
            (3, 2 * h),
            (4, 4 * h),
            (5, 8 * h),
            (6, 12 * h), // 16h 被截到 12h
            (7, 12 * h),
            (u32::MAX, 12 * h), // 指数溢出也不能 panic
        ];
        for (failures, delay) in steps {
            assert_eq!(
                next_due(1000, failures, 0),
                1000 + delay,
                "failures = {failures}"
            );
        }
        // 失败退避不加抖动。
        assert_eq!(next_due(1000, 3, 30 * 60_000), 1000 + 2 * h);
    }

    #[test]
    fn times_saturate_instead_of_overflowing() {
        assert_eq!(next_due(u64::MAX, 0, JITTER_MAX_MS), u64::MAX);
        assert_eq!(next_due(u64::MAX, 0, 0), u64::MAX);
        assert_eq!(next_due(u64::MAX, 1, 0), u64::MAX);

        let mut s = SyncState::fresh("0123456789abcdef");
        s.last_success_ms = u64::MAX - 1000;
        // 加法饱和到 u64::MAX，不 panic；此时自然已经到期。
        assert!(startup_due(&s, u64::MAX));
    }

    #[test]
    fn auto_sync_off_never_due() {
        let mut s = SyncState::fresh("0123456789abcdef");
        s.auto_sync = false;
        assert!(!is_due(&s, u64::MAX));
        assert!(!startup_due(&s, u64::MAX));
    }

    #[test]
    fn due_flags() {
        let mut s = SyncState::fresh("0123456789abcdef");
        assert!(startup_due(&s, 1));
        s.last_success_ms = 1000;
        assert!(!startup_due(&s, 1000 + 11 * 3600_000));
        assert!(startup_due(&s, 1000 + 12 * 3600_000));
        assert!(is_due(&s, 1)); // 还没排过期：配置后的第一次定时也该跑
        s.next_due_ms = 5000;
        assert!(!is_due(&s, 4999));
        assert!(is_due(&s, 5000));
        s.auto_sync = false;
        assert!(!is_due(&s, 5000));
    }
}
