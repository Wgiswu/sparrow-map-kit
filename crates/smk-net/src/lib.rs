//! HTTP 连接池、主机并发限制、QPS 限速、重试、AIMD/防封自适应并发与图像格式嗅探。

pub mod aimd;
pub mod error;
pub mod guard;
pub mod http_pool;
pub mod limiter;
pub mod sniff;

pub use aimd::{Aimd, Kind as AimdKind};
pub use error::NetError;
pub use guard::{DomainGuard, RateLimitAction, RiskSignal, SafeSpeedController, provider_key};
pub use http_pool::{
    FetchOutcome, HttpPool, ProxyTestResult, resolve_effective_proxy_url, retry_fetch,
    retry_fetch_observed,
};
pub use limiter::{DynamicLimiter, DynamicPermit, HostLimiter, SourceRateLimiter};
pub use smk_core::redact_url;
pub use sniff::{ImgFmt, sniff};
