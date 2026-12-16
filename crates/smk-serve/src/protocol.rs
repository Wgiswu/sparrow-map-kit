//! 自定义协议路由器、CORS、Range 切片与 HEAD 支持。

use async_trait::async_trait;
use bytes::Bytes;
use http::{HeaderMap, HeaderValue, Method, StatusCode};
use std::collections::HashMap;
use std::sync::Arc;

/// 协议请求抽象。
#[derive(Debug, Clone)]
pub struct ProtoRequest {
    /// HTTP 方法
    pub method: Method,
    /// 请求路径（以 `/` 开头）
    pub path: String,
    /// 可选查询字符串（不含 `?`）
    pub query: Option<String>,
    /// 请求头
    pub headers: HeaderMap,
}

/// 协议响应抽象。
#[derive(Debug, Clone)]
pub struct ProtoResponse {
    /// 状态码
    pub status: StatusCode,
    /// 响应头
    pub headers: HeaderMap,
    /// 响应体
    pub body: Bytes,
}

impl ProtoResponse {
    /// 构造纯文本响应。
    #[must_use]
    pub fn text(status: StatusCode, body: &str) -> Self {
        let mut headers = HeaderMap::new();
        headers.insert(
            http::header::CONTENT_TYPE,
            HeaderValue::from_static("text/plain; charset=utf-8"),
        );
        Self {
            status,
            headers,
            body: Bytes::copy_from_slice(body.as_bytes()),
        }
    }
}

/// 路由路径参数表。
#[derive(Debug, Default, Clone)]
pub struct Params {
    map: HashMap<String, String>,
}

impl Params {
    /// 获取路径参数值。
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&str> {
        self.map.get(key).map(String::as_str)
    }
}

/// 协议路由处理器 trait。
#[async_trait]
pub trait Route: Send + Sync {
    /// 处理匹配的请求。
    async fn handle(&self, req: &ProtoRequest, params: &Params) -> ProtoResponse;
}

#[derive(Clone)]
enum Segment {
    Literal(String),
    Param(String),
}

#[derive(Clone)]
struct RouteEntry {
    segments: Vec<Segment>,
    handler: Arc<dyn Route>,
}

/// 前缀与 `:param` 路径路由器。
#[derive(Clone, Default)]
pub struct ProtocolRouter {
    routes: Vec<RouteEntry>,
}

impl std::fmt::Debug for ProtocolRouter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProtocolRouter")
            .field("route_count", &self.routes.len())
            .finish()
    }
}

impl ProtocolRouter {
    /// 创建空路由器。
    #[must_use]
    pub fn new() -> Self {
        Self { routes: Vec::new() }
    }

    /// 注册一条路由（如 `"/tiles/:ds/:z/:x/:y"`）。
    pub fn route(&mut self, pattern: &str, handler: Arc<dyn Route>) {
        let segments = pattern
            .trim_matches('/')
            .split('/')
            .filter(|s| !s.is_empty())
            .map(|seg| {
                if let Some(name) = seg.strip_prefix(':') {
                    Segment::Param(name.to_owned())
                } else {
                    Segment::Literal(seg.to_owned())
                }
            })
            .collect();
        self.routes.push(RouteEntry { segments, handler });
    }

    /// 分发协议请求并统一处理 CORS、OPTIONS、Range 与 HEAD。
    pub async fn dispatch(&self, req: ProtoRequest) -> ProtoResponse {
        if req.method == Method::OPTIONS {
            let mut resp = ProtoResponse {
                status: StatusCode::NO_CONTENT,
                headers: HeaderMap::new(),
                body: Bytes::new(),
            };
            apply_cors_headers(&mut resp.headers, true);
            return resp;
        }

        let req_parts: Vec<&str> = req
            .path
            .trim_matches('/')
            .split('/')
            .filter(|s| !s.is_empty())
            .collect();

        let mut matched: Option<(&Arc<dyn Route>, Params)> = None;
        for entry in &self.routes {
            if entry.segments.len() != req_parts.len() {
                continue;
            }
            let mut params = Params::default();
            let mut ok = true;
            for (pat, actual) in entry.segments.iter().zip(req_parts.iter()) {
                match pat {
                    Segment::Literal(lit) => {
                        if lit != actual {
                            ok = false;
                            break;
                        }
                    }
                    Segment::Param(key) => {
                        params.map.insert(key.clone(), (*actual).to_owned());
                    }
                }
            }
            if ok {
                matched = Some((&entry.handler, params));
                break;
            }
        }

        let mut resp = if let Some((handler, params)) = matched {
            handler.handle(&req, &params).await
        } else {
            ProtoResponse::text(StatusCode::NOT_FOUND, "not found")
        };

        // 单区间 Range 处理
        if resp.status == StatusCode::OK
            && let Some(range_hdr) = req
                .headers
                .get(http::header::RANGE)
                .and_then(|v| v.to_str().ok())
        {
            let total = resp.body.len();
            match parse_byte_range(range_hdr, total) {
                RangeParse::Single(start, end) => {
                    let sliced = resp.body.slice(start..=end);
                    resp.status = StatusCode::PARTIAL_CONTENT;
                    if let Ok(val) = HeaderValue::from_str(&format!("bytes {start}-{end}/{total}"))
                    {
                        resp.headers.insert(http::header::CONTENT_RANGE, val);
                    }
                    resp.body = sliced;
                }
                RangeParse::Invalid => {
                    resp.status = StatusCode::RANGE_NOT_SATISFIABLE;
                    if let Ok(val) = HeaderValue::from_str(&format!("bytes */{total}")) {
                        resp.headers.insert(http::header::CONTENT_RANGE, val);
                    }
                    resp.body = Bytes::new();
                }
                RangeParse::MultiOrIgnore => {}
            }
        }

        resp.headers.insert(
            http::header::ACCEPT_RANGES,
            HeaderValue::from_static("bytes"),
        );
        if let Ok(len_val) = HeaderValue::from_str(&resp.body.len().to_string()) {
            resp.headers.insert(http::header::CONTENT_LENGTH, len_val);
        }
        apply_cors_headers(&mut resp.headers, false);

        if req.method == Method::HEAD {
            resp.body = Bytes::new();
        }
        resp
    }
}

fn apply_cors_headers(headers: &mut HeaderMap, is_preflight: bool) {
    headers.insert(
        http::header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    headers.insert(
        http::header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static("Content-Range, Accept-Ranges, Content-Length, Content-Type"),
    );
    if is_preflight {
        headers.insert(
            http::header::ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("GET, HEAD, OPTIONS"),
        );
        headers.insert(
            http::header::ACCESS_CONTROL_ALLOW_HEADERS,
            HeaderValue::from_static("Range"),
        );
    }
}

/// `Range` 头解析结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeParse {
    /// 合法单区间 `[start, end]`（闭区间）
    Single(usize, usize),
    /// 区间非法或越界（返回 416）
    Invalid,
    /// 多区间或非 bytes 单位（忽略 Range，返回 200 全量）
    MultiOrIgnore,
}

/// 解析 HTTP `Range` 请求头。
#[must_use]
pub fn parse_byte_range(header: &str, total: usize) -> RangeParse {
    let trimmed = header.trim();
    if trimmed.is_empty() {
        return RangeParse::MultiOrIgnore;
    }
    let Some(spec) = trimmed.strip_prefix("bytes=") else {
        return RangeParse::MultiOrIgnore;
    };
    let spec = spec.trim();
    if spec.is_empty() {
        return RangeParse::Invalid;
    }
    if spec.contains(',') {
        return RangeParse::MultiOrIgnore;
    }
    let Some((a_str, b_str)) = spec.split_once('-') else {
        return RangeParse::Invalid;
    };
    if total == 0 {
        return RangeParse::Invalid;
    }

    let a_str = a_str.trim();
    let b_str = b_str.trim();

    if a_str.is_empty() {
        // bytes=-n
        let Ok(n) = b_str.parse::<usize>() else {
            return RangeParse::Invalid;
        };
        if n == 0 {
            return RangeParse::Invalid;
        }
        let start = total.saturating_sub(n);
        let end = total - 1;
        return RangeParse::Single(start, end);
    }

    let Ok(start) = a_str.parse::<usize>() else {
        return RangeParse::Invalid;
    };
    if start >= total {
        return RangeParse::Invalid;
    }

    if b_str.is_empty() {
        // bytes=a-
        return RangeParse::Single(start, total - 1);
    }

    let Ok(end_raw) = b_str.parse::<usize>() else {
        return RangeParse::Invalid;
    };
    if start > end_raw {
        return RangeParse::Invalid;
    }
    RangeParse::Single(start, end_raw.min(total - 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_parsing_covers_all_cases() {
        assert_eq!(
            parse_byte_range("bytes=10-19", 100),
            RangeParse::Single(10, 19)
        );
        assert_eq!(
            parse_byte_range("bytes=90-", 100),
            RangeParse::Single(90, 99)
        );
        assert_eq!(
            parse_byte_range("bytes=-15", 100),
            RangeParse::Single(85, 99)
        );
        assert_eq!(parse_byte_range("bytes=100-110", 100), RangeParse::Invalid);
        assert_eq!(parse_byte_range("bytes=20-10", 100), RangeParse::Invalid);
        assert_eq!(
            parse_byte_range("bytes=0-1,5-6", 100),
            RangeParse::MultiOrIgnore
        );
        assert_eq!(parse_byte_range("", 100), RangeParse::MultiOrIgnore);
    }

    #[tokio::test]
    async fn router_handles_range_head_and_cors() {
        let mut router = ProtocolRouter::new();
        router.route("/spike/range/:bytes", Arc::new(crate::SpikeRangeRoute));

        let mut hdrs = HeaderMap::new();
        hdrs.insert(
            http::header::RANGE,
            HeaderValue::from_static("bytes=100-199"),
        );
        let resp = router
            .dispatch(ProtoRequest {
                method: Method::GET,
                path: "/spike/range/1024".to_owned(),
                query: None,
                headers: hdrs,
            })
            .await;
        assert_eq!(resp.status, StatusCode::PARTIAL_CONTENT);
        assert_eq!(resp.body.len(), 100);
        assert_eq!(resp.body[0], 100);
        assert_eq!(
            resp.headers
                .get(http::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok()),
            Some("bytes 100-199/1024")
        );

        let head = router
            .dispatch(ProtoRequest {
                method: Method::HEAD,
                path: "/spike/range/500".to_owned(),
                query: None,
                headers: HeaderMap::new(),
            })
            .await;
        assert_eq!(head.status, StatusCode::OK);
        assert!(head.body.is_empty());
        assert_eq!(
            head.headers
                .get(http::header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok()),
            Some("500")
        );
    }
}
