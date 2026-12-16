//! `smk://` 自定义协议路由与缓存读取器（无 tauri 依赖）。

pub mod http_server;
pub mod live;
pub mod protocol;
pub mod readers;

pub use http_server::{LocalTileServer, ServerStatus, build_http_router_with_readers};
pub use live::LiveTileCache;
pub use protocol::{Params, ProtoRequest, ProtoResponse, ProtocolRouter, Route, parse_byte_range};
pub use readers::TileReaders;

use bytes::Bytes;
use http::{HeaderMap, HeaderValue, StatusCode};
use image::{ImageEncoder, Rgba, RgbaImage, codecs::png::PngEncoder};
use smk_core::Settings;
use smk_net::{HttpPool, sniff};
use smk_store::Catalog;
use smk_tiles::{CredStore, SourceRegistry};
use std::sync::Arc;
use tokio::sync::watch;

/// 注册 M0/M1 默认协议路由并返回共享的 [`TileReaders`] 池（供本地 HTTP 服务复用）。
#[must_use]
pub fn build_default_router_with_readers(
    catalog: Catalog,
    sources: SourceRegistry,
    creds: CredStore,
    http: HttpPool,
    settings: watch::Receiver<Arc<Settings>>,
) -> (ProtocolRouter, TileReaders) {
    let mut router = ProtocolRouter::new();
    router.route("/health", Arc::new(HealthRoute));
    router.route("/spike/range/:bytes", Arc::new(SpikeRangeRoute));
    router.route("/spike/tile/:z/:x/:y", Arc::new(SpikeTileRoute));

    let readers = TileReaders::new(catalog);
    router.route(
        "/tiles/:ds/:z/:x/:y",
        Arc::new(MbtilesTileRoute {
            readers: readers.clone(),
        }),
    );

    let cache_mb = settings.borrow().preview.cache_mb;
    let live_cache = LiveTileCache::new(cache_mb);
    router.route(
        "/live/:source/:z/:x/:y",
        Arc::new(live::LiveProxyRoute::new(
            sources, creds, http, live_cache, settings,
        )),
    );
    (router, readers)
}

/// 注册 M0/M1 默认协议路由：`/health`、`/spike/*`、`/tiles/*`、`/live/*`。
#[must_use]
pub fn build_default_router(
    catalog: Catalog,
    sources: SourceRegistry,
    creds: CredStore,
    http: HttpPool,
    settings: watch::Receiver<Arc<Settings>>,
) -> ProtocolRouter {
    build_default_router_with_readers(catalog, sources, creds, http, settings).0
}

struct HealthRoute;

#[async_trait::async_trait]
impl Route for HealthRoute {
    async fn handle(&self, _req: &ProtoRequest, _params: &Params) -> ProtoResponse {
        ProtoResponse::text(StatusCode::OK, "ok")
    }
}

struct SpikeRangeRoute;

#[async_trait::async_trait]
impl Route for SpikeRangeRoute {
    async fn handle(&self, _req: &ProtoRequest, params: &Params) -> ProtoResponse {
        let len: usize = params
            .get("bytes")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0)
            .min(128 * 1024 * 1024);

        let data: Vec<u8> = (0..len)
            .map(|i| u8::try_from(i % 251).unwrap_or(0))
            .collect();
        let mut headers = HeaderMap::new();
        headers.insert(
            http::header::CONTENT_TYPE,
            HeaderValue::from_static("application/octet-stream"),
        );
        ProtoResponse {
            status: StatusCode::OK,
            headers,
            body: Bytes::from(data),
        }
    }
}

struct SpikeTileRoute;

#[async_trait::async_trait]
impl Route for SpikeTileRoute {
    async fn handle(&self, _req: &ProtoRequest, params: &Params) -> ProtoResponse {
        let z: u8 = params.get("z").and_then(|s| s.parse().ok()).unwrap_or(0);
        let x: u32 = params.get("x").and_then(|s| s.parse().ok()).unwrap_or(0);
        let y_raw = params.get("y").unwrap_or("0");
        let y: u32 = y_raw
            .split('.')
            .next()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);

        let png = tokio::task::spawn_blocking(move || render_spike_tile(z, x, y))
            .await
            .unwrap_or_default();

        let mut headers = HeaderMap::new();
        headers.insert(
            http::header::CONTENT_TYPE,
            HeaderValue::from_static("image/png"),
        );
        headers.insert(
            http::header::CACHE_CONTROL,
            HeaderValue::from_static("max-age=3600"),
        );
        ProtoResponse {
            status: StatusCode::OK,
            headers,
            body: png,
        }
    }
}

fn render_spike_tile(z: u8, x: u32, y: u32) -> Bytes {
    let mut h = u64::from(z).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    h ^= u64::from(x).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= u64::from(y).wrapping_mul(0x94D0_49BB_1331_11EB);
    let r = u8::try_from((h >> 8) & 0x7F)
        .unwrap_or(80)
        .saturating_add(100);
    let g = u8::try_from((h >> 16) & 0x7F)
        .unwrap_or(80)
        .saturating_add(100);
    let b = u8::try_from((h >> 24) & 0x7F)
        .unwrap_or(80)
        .saturating_add(100);

    let mut img = RgbaImage::from_pixel(256, 256, Rgba([r, g, b, 255]));
    let border = Rgba([0, 0, 0, 255]);
    for i in 0..256 {
        img.put_pixel(i, 0, border);
        img.put_pixel(i, 255, border);
        img.put_pixel(0, i, border);
        img.put_pixel(255, i, border);
    }

    let mut buf = Vec::with_capacity(2048);
    let enc = PngEncoder::new(&mut buf);
    let _ = enc.write_image(img.as_raw(), 256, 256, image::ExtendedColorType::Rgba8);
    Bytes::from(buf)
}

struct MbtilesTileRoute {
    readers: TileReaders,
}

#[async_trait::async_trait]
impl Route for MbtilesTileRoute {
    async fn handle(&self, _req: &ProtoRequest, params: &Params) -> ProtoResponse {
        let Some(ds) = params.get("ds") else {
            return ProtoResponse::text(StatusCode::BAD_REQUEST, "missing dataset");
        };
        let Ok(z) = params.get("z").unwrap_or("").parse::<u8>() else {
            return ProtoResponse::text(StatusCode::BAD_REQUEST, "invalid z");
        };
        let Ok(x) = params.get("x").unwrap_or("").parse::<u32>() else {
            return ProtoResponse::text(StatusCode::BAD_REQUEST, "invalid x");
        };
        let y_raw = params.get("y").unwrap_or("");
        let Ok(y) = y_raw.split('.').next().unwrap_or("").parse::<u32>() else {
            return ProtoResponse::text(StatusCode::BAD_REQUEST, "invalid y");
        };

        match self.readers.get_tile(ds, z, x, y).await {
            Ok(readers::TileLookup::Found(bytes)) => {
                let mime = sniff(&bytes).map_or("application/octet-stream", |f| f.mime());
                let mut headers = HeaderMap::new();
                if let Ok(v) = HeaderValue::from_str(mime) {
                    headers.insert(http::header::CONTENT_TYPE, v);
                }
                headers.insert(
                    http::header::CACHE_CONTROL,
                    HeaderValue::from_static("max-age=86400"),
                );
                ProtoResponse {
                    status: StatusCode::OK,
                    headers,
                    body: bytes,
                }
            }
            Ok(readers::TileLookup::Empty) => {
                let mut headers = HeaderMap::new();
                headers.insert(
                    http::header::CACHE_CONTROL,
                    HeaderValue::from_static("max-age=86400"),
                );
                ProtoResponse {
                    status: StatusCode::NO_CONTENT,
                    headers,
                    body: Bytes::new(),
                }
            }
            Ok(readers::TileLookup::NotFound) => {
                ProtoResponse::text(StatusCode::NOT_FOUND, "not found")
            }
            Err(e) => ProtoResponse::text(StatusCode::INTERNAL_SERVER_ERROR, &e.message),
        }
    }
}
