//! 跨任务服务商防封护盾（`DomainGuard`）与零配置安全极速并发控制器（`SafeSpeedController`）。

use dashmap::DashMap;
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

const RISK_WINDOW: usize = 20;
const RISK_TRIP_COUNT: usize = 3;
const RL_BURST_DEDUP: Duration = Duration::from_millis(1500);
const RL_WAVE_WINDOW: Duration = Duration::from_secs(120);
const SLOW_START_INTERVAL: Duration = Duration::from_millis(300);
const SLOW_START_MIN_SAMPLES: u32 = 6;
const BASELINE_SAMPLE_TARGET: usize = 30;
const RECENT_RTT_CAP: usize = 40;
const OUTCOME_WINDOW_CAP: usize = 100;

/// 单次请求向防封护盾上报的风险信号。
#[derive(Debug, Clone)]
pub enum RiskSignal {
    /// 正常响应（合法图像或 204/404 空瓦片）
    Ok,
    /// 上游返回 401 / 403 鉴权或访问拒绝
    Denied(u16),
    /// 疑似风控拦截页（HTML 验证码、非图像响应或风控重定向）
    Challenge(String),
}

/// 收到 `429` 限流后防封护盾给出的处置动作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RateLimitAction {
    /// 全局冷却指定时长后降速继续
    Cooldown(Duration),
    /// 持续高强度限流，触发保护性暂停
    Tripped(String),
}

/// 生成服务商级别的共享风控分组键。
///
/// 内置商业图源按 `group`（如 `谷歌` / `高德` / `天地图`）共享冷却门与熔断器，
/// 避免同服务商多任务叠加撞封 IP；自定义/测试图源按 `source_id` 隔离。
#[must_use]
pub fn provider_key(source_group: &str, source_id: &str) -> String {
    let g = source_group.trim();
    if !g.is_empty() && g != "自定义" {
        g.to_owned()
    } else {
        format!("source:{source_id}")
    }
}

#[derive(Debug, Default)]
struct ProviderGuardState {
    cooldown_until: Option<Instant>,
    last_rl_wave: Option<Instant>,
    rl_waves: VecDeque<Instant>,
    window: VecDeque<bool>,
    consecutive_risk: usize,
    tripped: Option<String>,
}

/// 应用级跨任务共享风控总线（按服务商分组）。
#[derive(Clone, Default, Debug)]
pub struct DomainGuard {
    providers: Arc<DashMap<String, Arc<Mutex<ProviderGuardState>>>>,
}

impl DomainGuard {
    /// 创建全局防封护盾。
    #[must_use]
    pub fn new() -> Self {
        Self {
            providers: Arc::new(DashMap::new()),
        }
    }

    fn entry(&self, provider: &str) -> Arc<Mutex<ProviderGuardState>> {
        self.providers
            .entry(provider.to_owned())
            .or_insert_with(|| Arc::new(Mutex::new(ProviderGuardState::default())))
            .clone()
    }

    /// 在任务重新启动或人工恢复前清理历史熔断标记（保留尚未结束的冷却窗口）。
    pub fn reset_provider(&self, provider: &str) {
        let state = self.entry(provider);
        let mut st = state.lock();
        st.tripped = None;
        st.consecutive_risk = 0;
        st.window.clear();
        st.rl_waves.clear();
        st.last_rl_wave = None;
    }

    /// 查询该服务商当前是否已处于保护性熔断状态。
    #[must_use]
    pub fn is_tripped(&self, provider: &str) -> Option<String> {
        self.providers
            .get(provider)
            .and_then(|e| e.lock().tripped.clone())
    }

    /// 若该服务商处于全局冷却期，则可取消地等待至冷却结束。
    pub async fn wait_cooldown(&self, provider: &str, cancel: &CancellationToken) {
        loop {
            if cancel.is_cancelled() {
                return;
            }
            let wait_for = self.providers.get(provider).and_then(|entry| {
                let st = entry.lock();
                let until = st.cooldown_until?;
                let now = Instant::now();
                until.checked_duration_since(now)
            });
            let Some(dur) = wait_for else {
                return;
            };
            if dur.is_zero() {
                return;
            }
            tokio::select! {
                biased;
                () = cancel.cancelled() => return,
                () = tokio::time::sleep(dur) => {}
            }
        }
    }

    /// 上报一次 `HTTP 429` 限流；同一波突发（1.5s 内）自动去重，新波次返回全局冷却或熔断指令。
    #[must_use]
    pub fn on_rate_limit(
        &self,
        provider: &str,
        retry_after: Option<Duration>,
        now: Instant,
    ) -> Option<RateLimitAction> {
        let state = self.entry(provider);
        let mut st = state.lock();

        if let Some(last) = st.last_rl_wave
            && now.saturating_duration_since(last) < RL_BURST_DEDUP
        {
            return None;
        }
        st.last_rl_wave = Some(now);

        while let Some(&front) = st.rl_waves.front() {
            if now.saturating_duration_since(front) > RL_WAVE_WINDOW {
                st.rl_waves.pop_front();
            } else {
                break;
            }
        }
        st.rl_waves.push_back(now);

        let wave_idx = st.rl_waves.len();
        let short_server_window = retry_after.is_some_and(|d| d <= Duration::from_secs(1));

        let default_cooldown = match wave_idx {
            1 => Duration::from_secs(3),
            2 => Duration::from_secs(8),
            3 => Duration::from_secs(15),
            _ => Duration::from_secs(25),
        };
        let cooldown = retry_after.map_or(default_cooldown, |ra| {
            ra.clamp(Duration::from_secs(1), Duration::from_secs(30))
        });

        let target_until = now + cooldown;
        st.cooldown_until = Some(
            st.cooldown_until
                .map_or(target_until, |cur| cur.max(target_until)),
        );

        let trip_waves = if short_server_window { 10 } else { 5 };
        if wave_idx >= trip_waves {
            let reason = format!(
                "上游持续触发 HTTP 429 限流（2 分钟内累计 {wave_idx} 轮），已自动暂停保护 IP，请稍后再试或切换代理节点"
            );
            st.tripped = Some(reason.clone());
            return Some(RateLimitAction::Tripped(reason));
        }

        Some(RateLimitAction::Cooldown(cooldown))
    }

    /// 记录一次请求风险结果；触发熔断阈值时返回中文原因并置为全局熔断态。
    #[allow(clippy::must_use_candidate)]
    pub fn record_outcome(&self, provider: &str, signal: RiskSignal) -> Option<String> {
        let state = self.entry(provider);
        let mut st = state.lock();

        if st.window.len() == RISK_WINDOW {
            st.window.pop_front();
        }

        match signal {
            RiskSignal::Ok => {
                st.window.push_back(false);
                st.consecutive_risk = 0;
                None
            }
            RiskSignal::Denied(status) => {
                st.window.push_back(true);
                st.consecutive_risk += 1;
                let risk_cnt = st.window.iter().filter(|&&b| b).count();
                if st.consecutive_risk >= RISK_TRIP_COUNT || risk_cnt >= RISK_TRIP_COUNT {
                    let reason = format!(
                        "检测到上游鉴权/访问拒绝 (HTTP {status})，已自动暂停保护 IP，请检查代理节点或图源凭据"
                    );
                    st.tripped = Some(reason.clone());
                    Some(reason)
                } else {
                    None
                }
            }
            RiskSignal::Challenge(detail) => {
                st.window.push_back(true);
                st.consecutive_risk += 1;
                let risk_cnt = st.window.iter().filter(|&&b| b).count();
                if st.consecutive_risk >= RISK_TRIP_COUNT || risk_cnt >= RISK_TRIP_COUNT {
                    let reason = format!(
                        "检测到风控拦截/验证码响应（{detail}），已立即暂停保护 IP，请更换代理节点或稍后再试"
                    );
                    st.tripped = Some(reason.clone());
                    Some(reason)
                } else {
                    None
                }
            }
        }
    }
}

/// 零配置「高速 + 防封」动态并发控制器。
///
/// 结合 2 秒快速慢启动、RTT 延迟膨胀提前减速、429 瞬降减半与无错温和回升。
#[derive(Debug, Clone)]
pub struct SafeSpeedController {
    limit: u32,
    min_conc: u32,
    target_conc: u32,
    max_conc: u32,
    in_slow_start: bool,
    last_change: Instant,
    last_rl_halve: Option<Instant>,
    samples_since_change: u32,
    errors_since_change: u32,
    baseline_samples: Vec<u32>,
    baseline_ms: Option<u32>,
    recent_rtts: VecDeque<u32>,
    window_ok: VecDeque<bool>,
}

impl SafeSpeedController {
    /// 创建安全极速并发控制器。
    #[must_use]
    pub fn new(target_conc: u32, max_conc: u32, slow_start: bool, now: Instant) -> Self {
        let target = target_conc.max(1);
        let ceiling = max_conc.max(target);
        let min_conc = if target <= 4 {
            1
        } else {
            (target / 12).clamp(2, 4)
        };
        let enable_ss = slow_start && target > 8;
        let initial = if enable_ss { 8 } else { target };

        Self {
            limit: initial,
            min_conc,
            target_conc: target,
            max_conc: ceiling,
            in_slow_start: enable_ss,
            last_change: now,
            last_rl_halve: None,
            samples_since_change: 0,
            errors_since_change: 0,
            baseline_samples: Vec::with_capacity(BASELINE_SAMPLE_TARGET),
            baseline_ms: None,
            recent_rtts: VecDeque::with_capacity(RECENT_RTT_CAP),
            window_ok: VecDeque::with_capacity(OUTCOME_WINDOW_CAP),
        }
    }

    /// 当前允许并发上限。
    #[must_use]
    pub const fn limit(&self) -> u32 {
        self.limit
    }

    /// 录入一次成功请求（含往返耗时 `millis`）；若并发调整则返回新上限。
    pub fn on_ok(&mut self, millis: u32, now: Instant) -> Option<u32> {
        self.push_outcome(true);
        self.samples_since_change = self.samples_since_change.saturating_add(1);

        if millis > 0 {
            if self.baseline_ms.is_none() {
                self.baseline_samples.push(millis);
                if self.baseline_samples.len() >= BASELINE_SAMPLE_TARGET {
                    self.baseline_samples.sort_unstable();
                    let mid = self.baseline_samples[self.baseline_samples.len() / 2];
                    self.baseline_ms = Some(mid.max(20));
                }
            }
            if self.recent_rtts.len() == RECENT_RTT_CAP {
                self.recent_rtts.pop_front();
            }
            self.recent_rtts.push_back(millis);
        }

        let elapsed = now.saturating_duration_since(self.last_change);

        // 1. 慢启动快速爬坡（每 300ms 翻倍直达推荐巡航并发）
        if self.in_slow_start {
            if elapsed >= SLOW_START_INTERVAL
                && self.samples_since_change >= SLOW_START_MIN_SAMPLES
                && self.errors_since_change == 0
            {
                let next = self.limit.saturating_mul(2).min(self.target_conc);
                if next >= self.target_conc {
                    self.in_slow_start = false;
                }
                if next != self.limit {
                    self.limit = next;
                    self.last_change = now;
                    self.samples_since_change = 0;
                    self.errors_since_change = 0;
                    return Some(next);
                }
            }
            return None;
        }

        // 2. RTT 延迟膨胀提前避让（排队延迟显著拉长且已有错误苗头时先减 25%）
        if let Some(base_ms) = self.baseline_ms
            && self.recent_rtts.len() >= 30
            && elapsed >= Duration::from_secs(5)
            && self.samples_since_change >= 30
        {
            let avg_rtt = self.recent_avg_rtt();
            let err_cnt = self.window_ok.iter().filter(|&&ok| !ok).count();
            if avg_rtt > base_ms.saturating_mul(4).max(1800)
                && err_cnt.saturating_mul(100) >= self.window_ok.len().saturating_mul(3)
            {
                let next = ((self.limit.saturating_mul(3)) / 4).max(self.min_conc);
                if next < self.limit {
                    self.limit = next;
                    self.last_change = now;
                    self.samples_since_change = 0;
                    self.errors_since_change = 0;
                    return Some(next);
                }
            }
        }

        // 3. 持续零错且 RTT 健康时，温和回升或试探至安全上界
        if self.limit < self.max_conc
            && elapsed >= Duration::from_secs(10)
            && self.samples_since_change >= 40
            && self.window_ok.iter().all(|&ok| ok)
        {
            let rtt_healthy = self.baseline_ms.is_none_or(|b| {
                self.recent_rtts.is_empty()
                    || self.recent_avg_rtt() <= b.saturating_mul(2).saturating_add(150)
            });
            if rtt_healthy {
                let gap = self.max_conc.saturating_sub(self.limit);
                let step = (gap / 6).clamp(2, 6);
                let next = self.limit.saturating_add(step).min(self.max_conc);
                if next != self.limit {
                    self.limit = next;
                    self.last_change = now;
                    self.samples_since_change = 0;
                    self.errors_since_change = 0;
                    return Some(next);
                }
            }
        }

        None
    }

    /// 收到 `429` 限流时瞬时减半并发（1.5s 突发窗内去重，避免并发爆发一次砍到底）。
    pub fn on_rate_limit(&mut self, now: Instant) -> Option<u32> {
        self.push_outcome(false);
        self.in_slow_start = false;
        self.errors_since_change = self.errors_since_change.saturating_add(1);

        if let Some(last) = self.last_rl_halve
            && now.saturating_duration_since(last) < RL_BURST_DEDUP
        {
            return None;
        }
        self.last_rl_halve = Some(now);

        let next = (self.limit / 2).max(self.min_conc);
        self.last_change = now;
        self.samples_since_change = 0;
        self.errors_since_change = 0;
        if next == self.limit {
            None
        } else {
            self.limit = next;
            Some(next)
        }
    }

    /// 记录非 429 错误或超时；超时比例显著升高时主动退让 25%。
    pub fn on_error(&mut self, is_timeout: bool, now: Instant) -> Option<u32> {
        self.push_outcome(false);
        self.samples_since_change = self.samples_since_change.saturating_add(1);
        self.errors_since_change = self.errors_since_change.saturating_add(1);

        if !is_timeout {
            return None;
        }
        let elapsed = now.saturating_duration_since(self.last_change);
        let total = self.window_ok.len();
        let err_cnt = self.window_ok.iter().filter(|&&ok| !ok).count();
        if total >= 30 && err_cnt.saturating_mul(10) > total && elapsed >= Duration::from_secs(4) {
            self.in_slow_start = false;
            let next = ((self.limit.saturating_mul(3)) / 4).max(self.min_conc);
            if next < self.limit {
                self.limit = next;
                self.last_change = now;
                self.samples_since_change = 0;
                self.errors_since_change = 0;
                return Some(next);
            }
        }
        None
    }

    fn push_outcome(&mut self, ok: bool) {
        if self.window_ok.len() == OUTCOME_WINDOW_CAP {
            self.window_ok.pop_front();
        }
        self.window_ok.push_back(ok);
    }

    fn recent_avg_rtt(&self) -> u32 {
        if self.recent_rtts.is_empty() {
            return 0;
        }
        let sum: u64 = self.recent_rtts.iter().map(|&v| u64::from(v)).sum();
        u32::try_from(sum / (self.recent_rtts.len() as u64)).unwrap_or(u32::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_guard_trips_on_three_challenges_or_denials() {
        let g = DomainGuard::new();
        assert!(
            g.record_outcome("谷歌", RiskSignal::Challenge("HTML 验证码".to_owned()))
                .is_none()
        );
        assert!(g.record_outcome("谷歌", RiskSignal::Ok).is_none());
        assert!(g.record_outcome("谷歌", RiskSignal::Denied(403)).is_none());
        let tripped = g.record_outcome("谷歌", RiskSignal::Challenge("HTML 验证码".to_owned()));
        assert!(tripped.is_some());
        assert!(g.is_tripped("谷歌").is_some());
        // 不同服务商互不影响
        assert!(g.is_tripped("高德").is_none());

        g.reset_provider("谷歌");
        assert!(g.is_tripped("谷歌").is_none());
    }

    #[test]
    fn domain_guard_dedups_rate_limit_burst_and_escalates() {
        let g = DomainGuard::new();
        let t0 = Instant::now();
        let first = g.on_rate_limit("谷歌", None, t0);
        assert_eq!(
            first,
            Some(RateLimitAction::Cooldown(Duration::from_secs(3)))
        );
        // 1.5s 内的并发 429 突发不重复计数
        assert_eq!(
            g.on_rate_limit("谷歌", None, t0 + Duration::from_millis(200)),
            None
        );
        // 下一波升级为 8s
        let second = g.on_rate_limit("谷歌", None, t0 + Duration::from_secs(4));
        assert_eq!(
            second,
            Some(RateLimitAction::Cooldown(Duration::from_secs(8)))
        );
    }

    #[test]
    fn safe_speed_slow_starts_and_halves_immediately_on_429() {
        let t0 = Instant::now();
        let mut ctrl = SafeSpeedController::new(48, 64, true, t0);
        assert_eq!(ctrl.limit(), 8);

        let mut now = t0 + Duration::from_millis(350);
        for _ in 0..6 {
            ctrl.on_ok(120, now);
        }
        assert_eq!(ctrl.limit(), 16);

        now += Duration::from_millis(350);
        for _ in 0..6 {
            ctrl.on_ok(120, now);
        }
        assert_eq!(ctrl.limit(), 32);

        now += Duration::from_millis(350);
        for _ in 0..6 {
            ctrl.on_ok(120, now);
        }
        assert_eq!(ctrl.limit(), 48);

        // 首次 429 立刻减半，无需等待 5 秒
        now += Duration::from_millis(100);
        assert_eq!(ctrl.on_rate_limit(now), Some(24));
        assert_eq!(ctrl.limit(), 24);
        // 同一波内去重
        assert_eq!(ctrl.on_rate_limit(now + Duration::from_millis(300)), None);
    }
}
