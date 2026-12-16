//! 本地 Mock 瓦片服务器与测试夹具（仅用于集成测试、基准测试与联调）。

use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::Response;
use axum::routing::get;
use bytes::Bytes;
use dashmap::DashMap;
use image::{ImageEncoder, Rgba, RgbaImage, codecs::png::PngEncoder};
use parking_lot::Mutex;
use rand::Rng;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

/// Mock 服务器行为配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MockConfig {
    /// 均匀随机延迟 `[min_ms, max_ms]`
    pub latency_ms: (u64, u64),
    /// 返回 503 的概率 `[0.0, 1.0]`
    pub rate_5xx: f64,
    /// 直接断开连接的概率（目前模拟为空响应关闭/502）
    pub rate_drop: f64,
    /// 每秒最大请求数，超过返回 429 + `Retry-After: 1`
    pub max_rps: Option<u32>,
    /// `(x + y) % n == 0` 时返回 404
    pub empty_every: Option<u32>,
    /// `(x * 7 + y) % n == 0` 时返回固定占位 PNG
    pub placeholder_every: Option<u32>,
    /// 校验指定请求头，不满足返回 403
    pub require_header: Option<(String, String)>,
    /// 校验指定查询参数，不满足返回 403
    pub require_query: Option<(String, String)>,
    /// 每个瓦片前 N 次请求返回 503（用于重试测试）
    pub fail_first_n_per_tile: u32,
    /// 是否启用 HTTP/2（目前 axum TCP 明文默认 HTTP/1.1）
    pub http2: bool,
    /// 返回 HTTP 200 HTML 验证码/风控页（用于防封熔断测试）
    pub challenge_html: bool,
}

impl Default for MockConfig {
    fn default() -> Self {
        Self {
            latency_ms: (0, 0),
            rate_5xx: 0.0,
            rate_drop: 0.0,
            max_rps: None,
            empty_every: None,
            placeholder_every: None,
            require_header: None,
            require_query: None,
            fail_first_n_per_tile: 0,
            http2: false,
            challenge_html: false,
        }
    }
}

/// Mock 服务器实时统计数据。
#[derive(Debug, Default)]
pub struct MockStats {
    /// 总请求次数
    pub total_requests: AtomicU64,
    /// 每个瓦片 `(z, x, y)` 被请求的次数
    pub tile_requests: DashMap<(u8, u32, u32), u32>,
    /// HTTP 状态码分布
    pub status_counts: DashMap<u16, u64>,
}

impl MockStats {
    fn record(&self, key: (u8, u32, u32), status: u16) -> u32 {
        self.total_requests.fetch_add(1, Ordering::Relaxed);
        let mut entry = self.tile_requests.entry(key).or_insert(0);
        *entry += 1;
        let attempt = *entry;
        drop(entry);
        *self.status_counts.entry(status).or_insert(0) += 1;
        attempt
    }

    fn bump_status(&self, status: u16) {
        *self.status_counts.entry(status).or_insert(0) += 1;
    }
}

struct ServerState {
    cfg: MockConfig,
    stats: Arc<MockStats>,
    palette_tiles: Vec<Bytes>,
    placeholder_tile: Bytes,
    rps_window: Mutex<VecDeque<Instant>>,
}

/// 运行中的本地 Mock 瓦片服务器。
pub struct MockServer {
    /// 实际监听地址
    pub addr: SocketAddr,
    /// 请求统计
    pub stats: Arc<MockStats>,
    placeholder_tile: Bytes,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl MockServer {
    /// 启动 Mock 服务器，绑定 `127.0.0.1:0` 随机可用端口。
    pub async fn start(cfg: MockConfig) -> Self {
        Self::start_on("127.0.0.1:0", cfg).await
    }

    /// 在指定地址上启动 Mock 服务器。
    pub async fn start_on(bind: &str, cfg: MockConfig) -> Self {
        let palette_tiles = generate_palette_tiles();
        let placeholder_tile = encode_solid_png(Rgba([220, 220, 220, 255]));
        let stats = Arc::new(MockStats::default());
        let srv_state = Arc::new(ServerState {
            cfg,
            stats: Arc::clone(&stats),
            palette_tiles,
            placeholder_tile: placeholder_tile.clone(),
            rps_window: Mutex::new(VecDeque::new()),
        });

        let app = Router::new()
            .route("/{z}/{x}/{file}", get(handle_tile))
            .with_state(srv_state);

        let listener = TcpListener::bind(bind)
            .await
            .expect("bind mock tile server");
        let addr = listener.local_addr().expect("local_addr");
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

        tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    let _ = shutdown_rx.await;
                })
                .await;
        });

        Self {
            addr,
            stats,
            placeholder_tile,
            shutdown_tx: Some(shutdown_tx),
        }
    }

    /// 返回 `{z}/{x}/{y}.png` 模板。
    #[must_use]
    pub fn url_template(&self) -> String {
        format!("http://{}/{{z}}/{{x}}/{{y}}.png", self.addr)
    }

    /// 获取“无数据”占位 PNG 的原始字节（用于计算其 hash）。
    #[must_use]
    pub fn placeholder_bytes(&self) -> Bytes {
        self.placeholder_tile.clone()
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

async fn handle_tile(
    State(st): State<Arc<ServerState>>,
    Path((z, x, file)): Path<(u8, u32, String)>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let y_str = file.split('.').next().unwrap_or(&file);
    let Ok(y) = y_str.parse::<u32>() else {
        return plain_resp(StatusCode::BAD_REQUEST, "invalid y");
    };

    if st.cfg.latency_ms.1 > 0 {
        let (lo, hi) = (
            st.cfg.latency_ms.0,
            st.cfg.latency_ms.1.max(st.cfg.latency_ms.0),
        );
        let delay = if lo == hi {
            lo
        } else {
            rand::rng().random_range(lo..=hi)
        };
        if delay > 0 {
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }
    }

    let attempt = st.stats.record((z, x, y), 0);

    // 鉴权检查
    if let Some((hk, hv)) = &st.cfg.require_header {
        let ok = headers
            .get(hk.as_str())
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v == hv);
        if !ok {
            st.stats.bump_status(403);
            return plain_resp(StatusCode::FORBIDDEN, "forbidden");
        }
    }
    if let Some((qk, qv)) = &st.cfg.require_query
        && query.get(qk).map(String::as_str) != Some(qv.as_str())
    {
        st.stats.bump_status(403);
        return plain_resp(StatusCode::FORBIDDEN, "forbidden");
    }

    // 速率限制检查
    if let Some(max_rps) = st.cfg.max_rps {
        let now = Instant::now();
        let mut win = st.rps_window.lock();
        while let Some(&front) = win.front() {
            if now.duration_since(front) >= Duration::from_secs(1) {
                win.pop_front();
            } else {
                break;
            }
        }
        if win.len() >= max_rps as usize {
            st.stats.bump_status(429);
            let mut resp = plain_resp(StatusCode::TOO_MANY_REQUESTS, "rate limited");
            resp.headers_mut()
                .insert("retry-after", HeaderValue::from_static("1"));
            return resp;
        }
        win.push_back(now);
    }

    // 前 N 次强制失败
    if attempt <= st.cfg.fail_first_n_per_tile {
        st.stats.bump_status(503);
        return plain_resp(StatusCode::SERVICE_UNAVAILABLE, "simulated first-N fail");
    }

    // 随机 5xx / drop
    if st.cfg.rate_5xx > 0.0 && rand::rng().random_bool(st.cfg.rate_5xx.clamp(0.0, 1.0)) {
        st.stats.bump_status(503);
        return plain_resp(StatusCode::SERVICE_UNAVAILABLE, "simulated 503");
    }
    if st.cfg.rate_drop > 0.0 && rand::rng().random_bool(st.cfg.rate_drop.clamp(0.0, 1.0)) {
        st.stats.bump_status(502);
        return plain_resp(StatusCode::BAD_GATEWAY, "simulated drop");
    }

    // 模拟 HTTP 200 HTML 验证码/拦截页
    if st.cfg.challenge_html {
        st.stats.bump_status(200);
        return Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/html; charset=utf-8")
            .body(Body::from(
                "<html><body>Please complete captcha</body></html>",
            ))
            .unwrap_or_else(|_| Response::new(Body::empty()));
    }

    // 空瓦片 404
    if let Some(every) = st.cfg.empty_every
        && every > 0
        && (x + y).is_multiple_of(every)
    {
        st.stats.bump_status(404);
        return plain_resp(StatusCode::NOT_FOUND, "empty");
    }

    // 占位图
    if let Some(every) = st.cfg.placeholder_every
        && every > 0
        && (x.wrapping_mul(7) + y).is_multiple_of(every)
    {
        st.stats.bump_status(200);
        return png_resp(st.placeholder_tile.clone());
    }

    let idx = tile_hash(z, x, y) % st.palette_tiles.len();
    st.stats.bump_status(200);
    png_resp(st.palette_tiles[idx].clone())
}

fn plain_resp(status: StatusCode, msg: &'static str) -> Response {
    Response::builder()
        .status(status)
        .header("content-type", "text/plain; charset=utf-8")
        .body(Body::from(msg))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

fn png_resp(bytes: Bytes) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "image/png")
        .body(Body::from(bytes))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

fn tile_hash(z: u8, x: u32, y: u32) -> usize {
    let mut h = u64::from(z).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    h ^= u64::from(x).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= u64::from(y).wrapping_mul(0x94D0_49BB_1331_11EB);
    usize::try_from(h % 64).unwrap_or(0)
}

fn generate_palette_tiles() -> Vec<Bytes> {
    (0..64u8)
        .map(|i| {
            let r = i.wrapping_mul(37).wrapping_add(40);
            let g = i.wrapping_mul(73).wrapping_add(60);
            let b = i.wrapping_mul(113).wrapping_add(80);
            encode_solid_png(Rgba([r, g, b, 255]))
        })
        .collect()
}

fn encode_solid_png(color: Rgba<u8>) -> Bytes {
    let img = RgbaImage::from_pixel(256, 256, color);
    let mut buf = Vec::with_capacity(2048);
    let encoder = PngEncoder::new(&mut buf);
    let _ = encoder.write_image(img.as_raw(), 256, 256, image::ExtendedColorType::Rgba8);
    Bytes::from(buf)
}
