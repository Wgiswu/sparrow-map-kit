//! HTTP 连接池、请求分类、指数退避重试与代理测试。

use crate::error::NetError;
use arc_swap::ArcSwap;
use backon::{BackoffBuilder, ExponentialBuilder};
use bytes::Bytes;
use http::HeaderMap;
use reqwest::{Client, Proxy, StatusCode, Version, redirect};
use serde::{Deserialize, Serialize};
use smk_core::{ProxyMode, Settings};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

const MAX_TILE_BYTES: usize = 16 * 1024 * 1024;
const DEFAULT_PROXY_TEST_URL: &str = "https://www.google.com/generate_204";

/// 单次瓦片请求分类结果。
#[derive(Debug, Clone)]
pub enum FetchOutcome {
    /// 2xx 且响应体非空
    Ok {
        /// 响应字节
        bytes: Bytes,
        /// `Content-Type` 响应头
        content_type: Option<String>,
        /// 是否使用了 HTTP/2
        http2: bool,
        /// 本次请求耗时（毫秒）
        millis: u32,
    },
    /// 204 / 404 / 410 等空瓦片状态
    Empty {
        /// HTTP 状态码
        status: u16,
    },
    /// 429 / 408 / 5xx / 网络波动 / 取消等可重试结果
    Retryable {
        /// 原因说明
        reason: String,
        /// 服务端返回的 `Retry-After` 等待时间
        retry_after: Option<Duration>,
    },
    /// 401 / 403 鉴权或访问拒绝
    Denied {
        /// HTTP 状态码
        status: u16,
    },
    /// 疑似风控拦截（如重定向至验证码/sorry 页面）
    Blocked {
        /// 拦截原因
        reason: String,
    },
    /// 不可恢复的客户端错误或响应体过大
    TileFailed {
        /// 失败原因
        reason: String,
    },
}

/// 代理测试结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct ProxyTestResult {
    /// 是否连通
    pub ok: bool,
    /// 耗时（毫秒）
    pub millis: u32,
    /// 失败原因
    pub error: Option<String>,
}

/// 可热重建的 HTTP 连接池。
#[derive(Clone)]
pub struct HttpPool {
    client: Arc<ArcSwap<Client>>,
}

impl std::fmt::Debug for HttpPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpPool").finish_non_exhaustive()
    }
}

impl HttpPool {
    /// 根据初始设置构建连接池，并监听设置变更自动重建客户端。
    pub fn new(mut settings_rx: watch::Receiver<Arc<Settings>>) -> Result<Self, NetError> {
        let initial = settings_rx.borrow().clone();
        let client = build_client(&initial)?;
        let pool = Self {
            client: Arc::new(ArcSwap::from_pointee(client)),
        };

        let weak_client = Arc::downgrade(&pool.client);
        let mut last_net = initial.net.clone();
        tokio::spawn(async move {
            while settings_rx.changed().await.is_ok() {
                let current = settings_rx.borrow().clone();
                if current.net == last_net {
                    continue;
                }
                last_net = current.net.clone();
                let Some(arc_client) = weak_client.upgrade() else {
                    break;
                };
                match build_client(&current) {
                    Ok(new_client) => {
                        arc_client.store(Arc::new(new_client));
                        tracing::info!("网络设置已更新，HTTP 连接池已重建");
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "重建 HTTP 客户端失败，保留旧连接池");
                    }
                }
            }
        });

        Ok(pool)
    }

    /// 仅根据静态设置构建（不开启后台监听，适合单次 CLI 或单元测试）。
    pub fn from_settings(settings: &Settings) -> Result<Self, NetError> {
        let client = build_client(settings)?;
        Ok(Self {
            client: Arc::new(ArcSwap::from_pointee(client)),
        })
    }

    /// 获取当前活跃的 `reqwest::Client` 快照。
    #[must_use]
    pub fn client(&self) -> Arc<Client> {
        self.client.load_full()
    }

    /// 通用 GET 请求并读取不超过 `max_bytes` 字节的响应体（复用连接池与代理设置）。
    pub async fn fetch_bytes(
        &self,
        url: &str,
        max_bytes: usize,
    ) -> Result<Bytes, smk_core::AppError> {
        let resp = self.client().get(url).send().await.map_err(|e| {
            smk_core::AppError::new(smk_core::ErrorCode::Network, "网络请求失败")
                .with_detail(e.to_string())
        })?;

        let status = resp.status();
        if status == StatusCode::NOT_FOUND {
            return Err(smk_core::AppError::new(
                smk_core::ErrorCode::NotFound,
                "远程资源不存在",
            ));
        }
        if !status.is_success() {
            return Err(smk_core::AppError::new(
                smk_core::ErrorCode::HttpStatus,
                format!("HTTP {}", status.as_u16()),
            ));
        }
        if let Some(len) = resp.content_length()
            && len > max_bytes as u64
        {
            return Err(smk_core::AppError::new(
                smk_core::ErrorCode::TooLarge,
                format!("响应体过大: {len} 字节"),
            ));
        }
        let bytes = resp.bytes().await.map_err(|e| {
            smk_core::AppError::new(smk_core::ErrorCode::Network, "读取响应体失败")
                .with_detail(e.to_string())
        })?;
        if bytes.len() > max_bytes {
            return Err(smk_core::AppError::new(
                smk_core::ErrorCode::TooLarge,
                format!("响应体超过上限 ({} 字节)", bytes.len()),
            ));
        }
        Ok(bytes)
    }

    /// 执行单次 HTTP GET 并分类为 [`FetchOutcome`]。
    pub async fn fetch(
        &self,
        url: &str,
        headers: &HeaderMap,
        cancel: &CancellationToken,
    ) -> FetchOutcome {
        if cancel.is_cancelled() {
            return FetchOutcome::Retryable {
                reason: "canceled".to_owned(),
                retry_after: None,
            };
        }

        let client = self.client();
        let started = Instant::now();
        let send_fut = client.get(url).headers(headers.clone()).send();

        let resp = tokio::select! {
            biased;
            () = cancel.cancelled() => {
                return FetchOutcome::Retryable {
                    reason: "canceled".to_owned(),
                    retry_after: None,
                };
            }
            res = send_fut => match res {
                Ok(r) => r,
                Err(e) => {
                    return FetchOutcome::Retryable {
                        reason: format!("请求失败: {e}"),
                        retry_after: None,
                    };
                }
            }
        };

        let status = resp.status();
        let final_url = resp.url().as_str().to_owned();
        if is_challenge_redirect_url(&final_url) {
            return FetchOutcome::Blocked {
                reason: "检测到上游重定向至验证码/风控页".to_owned(),
            };
        }
        let http2 = resp.version() == Version::HTTP_2;
        let content_type = resp
            .headers()
            .get(http::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned);
        let retry_after = resp
            .headers()
            .get(http::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(parse_retry_after);

        if status == StatusCode::NO_CONTENT
            || status == StatusCode::NOT_FOUND
            || status == StatusCode::GONE
        {
            return FetchOutcome::Empty {
                status: status.as_u16(),
            };
        }
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            return FetchOutcome::Denied {
                status: status.as_u16(),
            };
        }
        if status == StatusCode::TOO_MANY_REQUESTS {
            return FetchOutcome::Retryable {
                reason: "HTTP 429 限流".to_owned(),
                retry_after,
            };
        }
        if status == StatusCode::REQUEST_TIMEOUT || status.is_server_error() {
            return FetchOutcome::Retryable {
                reason: format!("HTTP {}", status.as_u16()),
                retry_after,
            };
        }
        if !status.is_success() {
            return FetchOutcome::TileFailed {
                reason: format!("HTTP {}", status.as_u16()),
            };
        }

        if let Some(len) = resp.content_length()
            && len > MAX_TILE_BYTES as u64
        {
            return FetchOutcome::TileFailed {
                reason: format!("响应体过大: {len} 字节"),
            };
        }

        let body_res = tokio::select! {
            biased;
            () = cancel.cancelled() => {
                return FetchOutcome::Retryable {
                    reason: "canceled".to_owned(),
                    retry_after: None,
                };
            }
            b = resp.bytes() => b,
        };

        let bytes = match body_res {
            Ok(b) => b,
            Err(e) => {
                return FetchOutcome::Retryable {
                    reason: format!("读取响应体失败: {e}"),
                    retry_after: None,
                };
            }
        };

        if bytes.is_empty() {
            return FetchOutcome::Empty {
                status: status.as_u16(),
            };
        }
        if bytes.len() > MAX_TILE_BYTES {
            return FetchOutcome::TileFailed {
                reason: format!("响应体超过 16 MiB ({} 字节)", bytes.len()),
            };
        }

        let millis = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);
        FetchOutcome::Ok {
            bytes,
            content_type,
            http2,
            millis,
        }
    }

    /// 测试当前代理/网络配置连通性。
    pub async fn proxy_test(&self, url: Option<&str>) -> ProxyTestResult {
        let target = url
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_PROXY_TEST_URL);
        let started = Instant::now();
        let res = self.client().get(target).send().await;
        let millis = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);
        match res {
            Ok(resp) => {
                if resp.status().is_success() {
                    ProxyTestResult {
                        ok: true,
                        millis,
                        error: None,
                    }
                } else {
                    ProxyTestResult {
                        ok: false,
                        millis,
                        error: Some(format!("HTTP {}", resp.status().as_u16())),
                    }
                }
            }
            Err(e) => ProxyTestResult {
                ok: false,
                millis,
                error: Some(e.to_string()),
            },
        }
    }
}

/// 原地指数退避重试封装。
pub async fn retry_fetch(
    pool: &HttpPool,
    url: &str,
    headers: &HeaderMap,
    retries: u8,
    cancel: &CancellationToken,
) -> FetchOutcome {
    retry_fetch_observed(pool, url, headers, retries, cancel, |_| {}).await
}

/// 原地指数退避重试封装（遇到 `HTTP 429` 立即回调通知限流控制层，不等全部重试耗尽）。
pub async fn retry_fetch_observed<F>(
    pool: &HttpPool,
    url: &str,
    headers: &HeaderMap,
    retries: u8,
    cancel: &CancellationToken,
    on_rate_limit: F,
) -> FetchOutcome
where
    F: Fn(Option<Duration>),
{
    let mut backoff = ExponentialBuilder::default()
        .with_min_delay(Duration::from_millis(500))
        .with_max_delay(Duration::from_secs(8))
        .with_factor(2.0)
        .with_jitter()
        .with_max_times(usize::from(retries))
        .build();

    let mut attempt = 0u8;
    loop {
        let outcome = pool.fetch(url, headers, cancel).await;
        match &outcome {
            FetchOutcome::Retryable {
                reason,
                retry_after,
            } => {
                if reason.contains("429") {
                    on_rate_limit(*retry_after);
                }
                if cancel.is_cancelled() || reason == "canceled" {
                    return outcome;
                }
                if attempt >= retries {
                    return outcome;
                }
                let base_wait = backoff.next().unwrap_or(Duration::from_secs(8));
                let wait = retry_after.map_or(base_wait, |ra| ra.max(base_wait));
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => {
                        return FetchOutcome::Retryable {
                            reason: "canceled".to_owned(),
                            retry_after: None,
                        };
                    }
                    () = tokio::time::sleep(wait) => {}
                }
                attempt += 1;
            }
            _ => return outcome,
        }
    }
}

fn is_challenge_redirect_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.contains("/sorry/")
        || lower.contains("/sorry?")
        || lower.contains("captcha")
        || lower.contains("antispider")
        || lower.contains("/sec/verify")
}

fn build_client(settings: &Settings) -> Result<Client, NetError> {
    let mut default_headers = HeaderMap::new();
    default_headers.insert(
        http::header::ACCEPT,
        http::HeaderValue::from_static("image/avif,image/webp,image/apng,image/*,*/*;q=0.8"),
    );
    default_headers.insert(
        http::header::ACCEPT_LANGUAGE,
        http::HeaderValue::from_static("zh-CN,zh;q=0.9,en;q=0.8"),
    );

    let mut builder = Client::builder()
        .user_agent(&settings.net.user_agent)
        .default_headers(default_headers)
        .connect_timeout(Duration::from_millis(u64::from(
            settings.net.connect_timeout_ms,
        )))
        .timeout(Duration::from_millis(u64::from(
            settings.net.request_timeout_ms,
        )))
        .pool_idle_timeout(Duration::from_secs(90))
        .pool_max_idle_per_host(128)
        .tcp_nodelay(true)
        .http2_adaptive_window(true)
        .gzip(true)
        .brotli(true)
        .redirect(redirect::Policy::limited(5));

    match settings.net.proxy.mode {
        ProxyMode::None => {
            builder = builder.no_proxy();
        }
        ProxyMode::System => {
            if let Some(proxy_url) = detect_windows_system_proxy()
                && let Ok(mut proxy) = Proxy::all(&proxy_url)
            {
                proxy = proxy.no_proxy(reqwest::NoProxy::from_string("localhost,127.0.0.1,::1"));
                builder = builder.proxy(proxy);
            }
        }
        ProxyMode::Http | ProxyMode::Socks5 => {
            let url = settings.net.proxy.url.trim();
            if url.is_empty() {
                return Err(NetError::InvalidProxy("代理 URL 不能为空".to_owned()));
            }
            let proxy = Proxy::all(url)
                .map_err(|e| NetError::InvalidProxy(format!("无法解析代理 URL: {e}")))?;
            builder = builder.proxy(proxy);
        }
    }

    Ok(builder.build()?)
}

/// 根据应用代理设置解析当前生效的代理 URL（供 HTTP 连接池与自动更新器复用）。
#[must_use]
pub fn resolve_effective_proxy_url(settings: &Settings) -> Option<String> {
    match settings.net.proxy.mode {
        ProxyMode::None => None,
        ProxyMode::System => detect_windows_system_proxy(),
        ProxyMode::Http | ProxyMode::Socks5 => {
            let u = settings.net.proxy.url.trim();
            if u.is_empty() {
                None
            } else {
                Some(u.to_owned())
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn detect_windows_system_proxy() -> Option<String> {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let key = hkcu
        .open_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings")
        .ok()?;
    let enable: u32 = key.get_value("ProxyEnable").unwrap_or(0);
    if enable == 0 {
        return None;
    }
    let server: String = key.get_value("ProxyServer").ok()?;
    let trimmed = server.trim();
    if trimmed.is_empty() {
        return None;
    }
    // 支持 "127.0.0.1:7897" 或 "http=127.0.0.1:7897;https=127.0.0.1:7897"
    let chosen = if trimmed.contains('=') {
        trimmed
            .split(';')
            .find_map(|part| {
                let (proto, addr) = part.split_once('=')?;
                if proto.eq_ignore_ascii_case("https") || proto.eq_ignore_ascii_case("http") {
                    Some(addr.trim().to_owned())
                } else {
                    None
                }
            })
            .unwrap_or_else(|| trimmed.to_owned())
    } else {
        trimmed.to_owned()
    };
    if chosen.contains("://") {
        Some(chosen)
    } else {
        Some(format!("http://{chosen}"))
    }
}

#[cfg(not(target_os = "windows"))]
fn detect_windows_system_proxy() -> Option<String> {
    None
}

/// 解析 `Retry-After` 头（支持秒数与 HTTP-date 两种格式）。
#[must_use]
pub fn parse_retry_after(raw: &str) -> Option<Duration> {
    let trimmed = raw.trim();
    if let Ok(secs) = trimmed.parse::<u64>() {
        return Some(Duration::from_secs(secs));
    }
    if let Ok(target) = httpdate::parse_http_date(trimmed) {
        let now = SystemTime::now();
        return target.duration_since(now).ok().or(Some(Duration::ZERO));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_retry_after_seconds_and_http_date() {
        assert_eq!(parse_retry_after("3"), Some(Duration::from_secs(3)));
        let future = httpdate::fmt_http_date(SystemTime::now() + Duration::from_secs(5));
        let parsed = parse_retry_after(&future).expect("http date");
        assert!(parsed <= Duration::from_secs(6));
    }
}
