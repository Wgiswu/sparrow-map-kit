//! AIMD（加性增、乘性减）自适应并发控制器。

use std::collections::VecDeque;
use std::time::{Duration, Instant};

const WINDOW_CAP: usize = 200;

/// 请求反馈类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// 成功（含正常空瓦片）
    Ok,
    /// 429 限流或请求超时
    Throttled,
    /// 其他错误
    OtherErr,
}

/// 纯逻辑 AIMD 控制器。
#[derive(Debug, Clone)]
pub struct Aimd {
    limit: u32,
    min: u32,
    max: u32,
    window: VecDeque<Kind>,
    last_change: Instant,
    samples_since_change: u32,
}

impl Aimd {
    /// 创建 AIMD 控制器。
    #[must_use]
    pub fn new(initial: u32, min: u32, max: u32, now: Instant) -> Self {
        let lo = min.max(1);
        let hi = max.max(lo);
        Self {
            limit: initial.clamp(lo, hi),
            min: lo,
            max: hi,
            window: VecDeque::with_capacity(WINDOW_CAP),
            last_change: now,
            samples_since_change: 0,
        }
    }

    /// 当前并发上限。
    #[must_use]
    pub const fn limit(&self) -> u32 {
        self.limit
    }

    /// 录入一次样本并判断是否调整并发；有调整时返回新值。
    pub fn on(&mut self, k: Kind, now: Instant) -> Option<u32> {
        if self.window.len() == WINDOW_CAP {
            self.window.pop_front();
        }
        self.window.push_back(k);
        self.samples_since_change = self.samples_since_change.saturating_add(1);

        let total = self.window.len();
        if total == 0 {
            return None;
        }
        let throttled = self
            .window
            .iter()
            .filter(|&&x| x == Kind::Throttled)
            .count();
        let errors = self
            .window
            .iter()
            .filter(|&&x| matches!(x, Kind::Throttled | Kind::OtherErr))
            .count();

        let elapsed = now.saturating_duration_since(self.last_change);

        // 减半：Throttled > 10%，且距上次调整 >= 50 样本 & >= 5 秒
        if throttled * 10 > total
            && self.samples_since_change >= 50
            && elapsed >= Duration::from_secs(5)
        {
            let next = (self.limit / 2).max(self.min);
            if next != self.limit {
                self.limit = next;
                self.last_change = now;
                self.samples_since_change = 0;
                return Some(next);
            }
        }

        // 加一：距上次调整 >= 10 秒，且总错误率 < 2%
        if elapsed >= Duration::from_secs(10) && errors * 50 < total {
            let next = (self.limit + 1).min(self.max);
            if next != self.limit {
                self.limit = next;
                self.last_change = now;
                self.samples_since_change = 0;
                return Some(next);
            }
        }

        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_on_throttling_and_recovers_slowly() {
        let t0 = Instant::now();
        let mut aimd = Aimd::new(32, 2, 64, t0);

        let t1 = t0 + Duration::from_secs(6);
        let mut decreased = None;
        for _ in 0..50 {
            if let Some(v) = aimd.on(Kind::Throttled, t1) {
                decreased = Some(v);
            }
        }
        assert_eq!(decreased, Some(16));
        assert_eq!(aimd.limit(), 16);

        // 冷却期内恢复正常请求，逐步稀释窗口内的限流样本
        let t_cool = t1 + Duration::from_secs(2);
        for _ in 0..195 {
            aimd.on(Kind::Ok, t_cool);
        }

        // 稳定 10 秒后窗口内错误率 < 2%，并发加一
        let t2 = t1 + Duration::from_secs(11);
        let mut increased = None;
        for _ in 0..10 {
            if let Some(v) = aimd.on(Kind::Ok, t2) {
                increased = Some(v);
            }
        }
        assert_eq!(increased, Some(17));
    }

    #[test]
    fn respects_min_and_max_bounds() {
        let t0 = Instant::now();
        let mut aimd = Aimd::new(2, 2, 3, t0);
        let t1 = t0 + Duration::from_secs(10);
        for _ in 0..100 {
            assert_eq!(aimd.on(Kind::Throttled, t1), None);
        }
        assert_eq!(aimd.limit(), 2);

        let t2 = t1 + Duration::from_secs(15);
        for _ in 0..200 {
            aimd.on(Kind::Ok, t2);
        }
        assert_eq!(aimd.limit(), 3);
        let t3 = t2 + Duration::from_secs(15);
        for _ in 0..200 {
            assert_eq!(aimd.on(Kind::Ok, t3), None);
        }
        assert_eq!(aimd.limit(), 3);
    }
}
