//! 时间戳工具函数。

use std::time::{SystemTime, UNIX_EPOCH};

/// 返回当前 UTC Unix 毫秒时间戳。
#[must_use]
pub fn now_ms() -> i64 {
    let dur = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from(dur.as_millis()).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn now_ms_is_positive() {
        assert!(now_ms() > 1_700_000_000_000);
    }
}
