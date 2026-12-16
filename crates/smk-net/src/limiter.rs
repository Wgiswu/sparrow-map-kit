//! 动态并发限制器、主机并发限制器与 QPS 令牌桶。

use dashmap::DashMap;
use governor::clock::DefaultClock;
use governor::state::{InMemoryState, NotKeyed};
use governor::{Quota, RateLimiter};
use parking_lot::Mutex;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// 支持运行时动态调整许可上限的并发信号量包装。
#[derive(Debug)]
pub struct DynamicLimiter {
    sem: Arc<Semaphore>,
    state: Mutex<LimiterState>,
}

#[derive(Debug)]
struct LimiterState {
    limit: u32,
    pending_shrink: u32,
}

/// [`DynamicLimiter`] 的许可守卫。
#[derive(Debug)]
pub struct DynamicPermit {
    limiter: Arc<DynamicLimiter>,
    permit: Option<OwnedSemaphorePermit>,
}

impl DynamicLimiter {
    /// 创建初始上限为 `initial` 的动态并发限制器。
    #[must_use]
    pub fn new(initial: u32) -> Arc<Self> {
        let initial = initial.max(1);
        Arc::new(Self {
            sem: Arc::new(Semaphore::new(initial as usize)),
            state: Mutex::new(LimiterState {
                limit: initial,
                pending_shrink: 0,
            }),
        })
    }

    /// 当前配置的并发上限。
    #[must_use]
    pub fn limit(&self) -> u32 {
        self.state.lock().limit
    }

    /// 异步获取一个执行许可。
    pub async fn acquire(self: &Arc<Self>) -> DynamicPermit {
        loop {
            let permit = self
                .sem
                .clone()
                .acquire_owned()
                .await
                .unwrap_or_else(|_| unreachable!("semaphore is never closed"));
            // 如果仍有待回收配额，优先回收掉再重新等待
            let should_drop = {
                let mut st = self.state.lock();
                if st.pending_shrink > 0 {
                    st.pending_shrink -= 1;
                    true
                } else {
                    false
                }
            };
            if should_drop {
                permit.forget();
                continue;
            }
            return DynamicPermit {
                limiter: Arc::clone(self),
                permit: Some(permit),
            };
        }
    }

    /// 调整并发上限。
    pub fn set_limit(&self, new_limit: u32) {
        let new_limit = new_limit.max(1);
        let mut st = self.state.lock();
        if new_limit == st.limit {
            return;
        }
        if new_limit > st.limit {
            let diff = new_limit - st.limit;
            st.limit = new_limit;
            if st.pending_shrink >= diff {
                st.pending_shrink -= diff;
            } else {
                let add = diff - st.pending_shrink;
                st.pending_shrink = 0;
                self.sem.add_permits(add as usize);
            }
        } else {
            let diff = st.limit - new_limit;
            st.limit = new_limit;
            st.pending_shrink += diff;
            // 立即回收当前空闲的 permit
            while st.pending_shrink > 0 {
                if let Ok(p) = self.sem.clone().try_acquire_owned() {
                    p.forget();
                    st.pending_shrink -= 1;
                } else {
                    break;
                }
            }
        }
    }
}

impl Drop for DynamicPermit {
    fn drop(&mut self) {
        if let Some(permit) = self.permit.take() {
            let should_forget = {
                let mut st = self.limiter.state.lock();
                if st.pending_shrink > 0 {
                    st.pending_shrink -= 1;
                    true
                } else {
                    false
                }
            };
            if should_forget {
                permit.forget();
            }
        }
    }
}

#[derive(Debug)]
struct HostBucket {
    sem: Arc<Semaphore>,
    upgraded_h2: AtomicBool,
    base_permits: u32,
    max_permits: u32,
}

/// 按主机名划分的并发限制器；HTTP/2 协商后自动扩容 4 倍（不超过全局并发）。
#[derive(Debug)]
pub struct HostLimiter {
    buckets: DashMap<String, Arc<HostBucket>>,
    per_host: u32,
    global_cap: u32,
}

impl HostLimiter {
    /// 创建主机并发限制器。
    #[must_use]
    pub fn new(per_host: u32, global_cap: u32) -> Self {
        let per_host = per_host.max(1);
        let global_cap = global_cap.max(per_host);
        Self {
            buckets: DashMap::new(),
            per_host,
            global_cap,
        }
    }

    /// 获取指定主机的并发信号量许可。
    pub async fn acquire(&self, host: &str) -> OwnedSemaphorePermit {
        let bucket = self
            .buckets
            .entry(host.to_ascii_lowercase())
            .or_insert_with(|| {
                Arc::new(HostBucket {
                    sem: Arc::new(Semaphore::new(self.per_host as usize)),
                    upgraded_h2: AtomicBool::new(false),
                    base_permits: self.per_host,
                    max_permits: self.global_cap,
                })
            })
            .clone();
        Arc::clone(&bucket.sem)
            .acquire_owned()
            .await
            .unwrap_or_else(|_| unreachable!("host semaphore is never closed"))
    }

    /// 在检测到 HTTP/2 响应后尝试将该主机并发扩至 4 倍（仅执行一次）。
    pub fn notify_http2(&self, host: &str) {
        if let Some(bucket) = self.buckets.get(&host.to_ascii_lowercase())
            && !bucket.upgraded_h2.swap(true, Ordering::AcqRel)
        {
            let target = bucket
                .base_permits
                .saturating_mul(4)
                .min(bucket.max_permits);
            let extra = target.saturating_sub(bucket.base_permits);
            if extra > 0 {
                bucket.sem.add_permits(extra as usize);
            }
        }
    }
}

/// 图源级 QPS 令牌桶限速器。
#[derive(Debug, Clone)]
pub struct SourceRateLimiter {
    inner: Option<Arc<RateLimiter<NotKeyed, InMemoryState, DefaultClock>>>,
}

impl SourceRateLimiter {
    /// 根据每秒请求数构造限速器（`0` 表示不限速）。
    #[must_use]
    pub fn new(qps: u32) -> Self {
        let inner =
            NonZeroU32::new(qps).map(|nz| Arc::new(RateLimiter::direct(Quota::per_second(nz))));
        Self { inner }
    }

    /// 等待一个可用令牌。
    pub async fn until_ready(&self) {
        if let Some(lim) = &self.inner {
            lim.until_ready().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;
    use tokio::time::{Duration, sleep};

    #[tokio::test]
    async fn dynamic_limiter_shrinks_active_concurrency() {
        let lim = DynamicLimiter::new(8);
        let p1 = lim.acquire().await;
        let p2 = lim.acquire().await;
        let p3 = lim.acquire().await;
        let p4 = lim.acquire().await;

        lim.set_limit(2);
        drop((p1, p2, p3, p4));

        let active = Arc::new(AtomicU32::new(0));
        let max_seen = Arc::new(AtomicU32::new(0));
        let mut handles = Vec::new();
        for _ in 0..8 {
            let l = Arc::clone(&lim);
            let act = Arc::clone(&active);
            let mx = Arc::clone(&max_seen);
            handles.push(tokio::spawn(async move {
                let _p = l.acquire().await;
                let cur = act.fetch_add(1, Ordering::SeqCst) + 1;
                mx.fetch_max(cur, Ordering::SeqCst);
                sleep(Duration::from_millis(15)).await;
                act.fetch_sub(1, Ordering::SeqCst);
            }));
        }
        for h in handles {
            h.await.expect("join");
        }
        assert!(max_seen.load(Ordering::SeqCst) <= 2);
    }
}
