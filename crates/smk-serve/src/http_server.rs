//! 本地只读 HTTP 瓦片服务（`axum`）：XYZ / TileJSON 3.0 / OGC WMTS 1.0.0。

use crate::readers::{TileLookup, TileReaders};
use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use smk_core::{AppError, ErrorCode};
use smk_net::sniff;
use smk_store::Catalog;
use smk_tiles::{DatasetInfo, DatasetKind, get_dataset, list_datasets};
use std::fmt::Write as _;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tower_http::cors::CorsLayer;

const WEBMERCATOR_MAX_EXTENT: f64 = 20_037_508.342_789_2;
const WMTS_Z0_SCALE_DENOM: f64 = 559_082_264.028_717_8;

/// 本地 HTTP 瓦片服务运行状态。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct ServerStatus {
    /// 是否正在运行
    pub running: bool,
    /// 实际监听端口（未运行时为 0）
    pub port: u16,
    /// 是否允许局域网访问（绑定 `0.0.0.0`）
    pub lan: bool,
    /// 本机基础地址（如 `http://127.0.0.1:18080`）
    pub local_url: String,
    /// 局域网访问地址列表（仅 `lan = true` 且探测到局域网 IP 时有值）
    pub lan_urls: Vec<String>,
}

#[derive(Clone)]
struct HttpState {
    catalog: Catalog,
    readers: TileReaders,
}

struct RunningServer {
    status: ServerStatus,
    shutdown_tx: Option<oneshot::Sender<()>>,
    join: JoinHandle<()>,
}

/// 可热启停的本地 HTTP 瓦片服务器控制器（支持多处安全共享）。
#[derive(Clone)]
pub struct LocalTileServer {
    catalog: Catalog,
    readers: TileReaders,
    inner: Arc<Mutex<Option<RunningServer>>>,
}

impl LocalTileServer {
    /// 创建本地 HTTP 服务控制器（与 `smk://` 共享 `TileReaders` 缓存池）。
    #[must_use]
    pub fn new(catalog: Catalog, readers: TileReaders) -> Self {
        Self {
            catalog,
            readers,
            inner: Arc::new(Mutex::new(None)),
        }
    }

    /// 查询当前服务状态。
    #[must_use]
    pub fn status(&self) -> ServerStatus {
        self.inner
            .lock()
            .as_ref()
            .map_or_else(ServerStatus::default, |r| r.status.clone())
    }

    /// 启动（或按新配置重启）本地 HTTP 瓦片服务。
    pub async fn start(&self, port: u16, lan: bool) -> Result<ServerStatus, AppError> {
        // 先优雅停止旧实例，确保端口干净释放
        self.stop().await;

        let host = if lan { "0.0.0.0" } else { "127.0.0.1" };
        let bind_addr = format!("{host}:{port}");
        let listener = TcpListener::bind(&bind_addr).await.map_err(|e| {
            AppError::new(
                ErrorCode::Io,
                format!("无法绑定本地服务地址 {bind_addr}（端口可能被占用）"),
            )
            .with_detail(e.to_string())
        })?;

        let actual_addr: SocketAddr = listener.local_addr().map_err(|e| {
            AppError::new(ErrorCode::Io, "获取本地监听地址失败").with_detail(e.to_string())
        })?;
        let actual_port = actual_addr.port();
        let local_url = format!("http://127.0.0.1:{actual_port}");
        let lan_urls = if lan {
            detect_lan_ipv4()
                .into_iter()
                .map(|ip| format!("http://{ip}:{actual_port}"))
                .collect()
        } else {
            Vec::new()
        };

        let status = ServerStatus {
            running: true,
            port: actual_port,
            lan,
            local_url: local_url.clone(),
            lan_urls,
        };

        let state = HttpState {
            catalog: self.catalog.clone(),
            readers: self.readers.clone(),
        };
        let app = build_http_router(state);
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

        let join = tokio::spawn(async move {
            let server = axum::serve(listener, app).with_graceful_shutdown(async {
                let _ = shutdown_rx.await;
            });
            if let Err(err) = server.await {
                tracing::error!(error = %err, "本地 HTTP 瓦片服务异常退出");
            }
        });

        tracing::info!(
            port = actual_port,
            lan,
            url = %local_url,
            "本地 HTTP 瓦片服务已启动"
        );

        *self.inner.lock() = Some(RunningServer {
            status: status.clone(),
            shutdown_tx: Some(shutdown_tx),
            join,
        });

        Ok(status)
    }

    /// 停止本地 HTTP 瓦片服务并等待端口释放。
    pub async fn stop(&self) {
        let running = self.inner.lock().take();
        if let Some(mut r) = running {
            if let Some(tx) = r.shutdown_tx.take() {
                let _ = tx.send(());
            }
            let _ = r.join.await;
            tracing::info!(port = r.status.port, "本地 HTTP 瓦片服务已停止");
        }
    }
}

/// 构建带宽松 CORS 的 axum 路由器（也方便 CLI 直接运行）。
pub fn build_http_router_with_readers(catalog: Catalog, readers: TileReaders) -> Router {
    build_http_router(HttpState { catalog, readers })
}

fn build_http_router(state: HttpState) -> Router {
    Router::new()
        .route("/", get(index_handler))
        .route("/health", get(health_handler))
        .route("/tiles/{ds}/tilejson.json", get(tilejson_handler))
        .route("/tiles/{ds}/{z}/{x}/{y}", get(tile_handler))
        .route("/terrain/{ds}/layer.json", get(terrain_layer_handler))
        .route("/terrain/{ds}/{z}/{x}/{y}", get(terrain_tile_handler))
        .route("/wmts/1.0.0/WMTSCapabilities.xml", get(wmts_handler))
        .layer(CorsLayer::permissive())
        .with_state(state)
}

async fn health_handler() -> &'static str {
    "ok"
}

fn resolve_base_url(headers: &HeaderMap) -> String {
    if let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) {
        let trimmed = host.trim();
        if !trimmed.is_empty() {
            return format!("http://{trimmed}");
        }
    }
    "http://127.0.0.1".to_owned()
}

fn escape_xml(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

async fn index_handler(State(state): State<HttpState>, headers: HeaderMap) -> Response {
    let base = resolve_base_url(&headers);
    let datasets = list_datasets(&state.catalog, Some(DatasetKind::Tiles))
        .await
        .unwrap_or_default();
    let terrains = list_datasets(&state.catalog, Some(DatasetKind::Terrain))
        .await
        .unwrap_or_default();
    let wmts_url = format!("{base}/wmts/1.0.0/WMTSCapabilities.xml");

    let mut rows = String::new();
    for ds in &datasets {
        if !ds.exists {
            continue;
        }
        let xyz = format!("{base}/tiles/{}/{{z}}/{{x}}/{{y}}", ds.id);
        let tj = format!("{base}/tiles/{}/tilejson.json", ds.id);
        let z_range = match (ds.min_zoom, ds.max_zoom) {
            (Some(a), Some(b)) => format!("z{a}–z{b}"),
            _ => "--".to_owned(),
        };
        let datum = ds
            .datum
            .map_or_else(|| "WGS84".to_owned(), |d| d.to_string());
        let _ = write!(
            rows,
            "<tr><td><strong>{}</strong><div class=\"sub\">{} · {}</div></td><td><code>{}</code></td><td><a href=\"{}\" target=\"_blank\">TileJSON</a></td></tr>",
            escape_xml(&ds.title),
            escape_xml(&z_range),
            escape_xml(&datum),
            escape_xml(&xyz),
            escape_xml(&tj),
        );
    }

    if rows.is_empty() {
        rows.push_str("<tr><td colspan=\"3\" class=\"empty\">当前暂无可用离线瓦片数据集</td></tr>");
    }

    let mut terrain_rows = String::new();
    for ds in &terrains {
        if !ds.exists {
            continue;
        }
        let terrain_base = format!("{base}/terrain/{}/", ds.id);
        let layer_url = format!("{base}/terrain/{}/layer.json", ds.id);
        let z_range = match (ds.min_zoom, ds.max_zoom) {
            (Some(a), Some(b)) => format!("z{a}–z{b}"),
            _ => "--".to_owned(),
        };
        let _ = write!(
            terrain_rows,
            "<tr><td><strong>{}</strong><div class=\"sub\">{} · Quantized-Mesh 1.0</div></td><td><code>{}</code></td><td><a href=\"{}\" target=\"_blank\">layer.json</a></td></tr>",
            escape_xml(&ds.title),
            escape_xml(&z_range),
            escape_xml(&terrain_base),
            escape_xml(&layer_url),
        );
    }
    if terrain_rows.is_empty() {
        terrain_rows.push_str(
            "<tr><td colspan=\"3\" class=\"empty\">当前暂无 Cesium 3D 地形数据集</td></tr>",
        );
    }

    let html = format!(
        "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\"/><title>麻雀地图工具箱 · 本地瓦片与地形服务</title>\
<style>body{{font-family:-apple-system,'Segoe UI','PingFang SC',sans-serif;background:#f8f9fb;color:#191c1e;margin:0;padding:32px;}}\
.wrap{{max-width:960px;margin:0 auto;}}h1{{font-size:20px;margin:0 0 6px;}}h2{{font-size:15px;margin:0 0 10px;}}p{{color:#434655;font-size:13px;margin:0 0 18px;}}\
.card{{background:#fff;border:1px solid #e5e8f0;border-radius:12px;padding:18px 20px;margin-bottom:16px;}}\
code{{background:#f2f4f6;padding:3px 6px;border-radius:5px;font-size:12px;word-break:break-all;}}\
table{{width:100%;border-collapse:collapse;font-size:13px;}}th,td{{text-align:left;padding:10px 8px;border-bottom:1px solid #eceef4;}}\
th{{color:#737686;font-weight:600;font-size:12px;}}.sub{{color:#737686;font-size:11px;margin-top:2px;}}\
a{{color:#2563eb;text-decoration:none;}}a:hover{{text-decoration:underline;}}.empty{{color:#737686;text-align:center;padding:24px;}}</style></head>\
<body><div class=\"wrap\"><h1>麻雀地图工具箱 · 本地离线瓦片与 3D 地形服务</h1>\
<p>支持 QGIS / ArcGIS / Cesium / MapLibre 直接加载离线瓦片（散文件目录与 MBTiles）与 Cesium Quantized-Mesh 1.0 地形。</p>\
<div class=\"card\"><strong>WMTS Capabilities 地址（QGIS 添加 WMS/WMTS 图层）</strong><div style=\"margin-top:8px\">\
<a href=\"{wmts}\" target=\"_blank\"><code>{wmts}</code></a></div></div>\
<div class=\"card\"><h2>离线影像 / 栅格瓦片（XYZ / TileJSON）</h2><table><thead><tr><th>数据集</th><th>XYZ 瓦片地址</th><th>元数据</th></tr></thead><tbody>{rows}</tbody></table></div>\
<div class=\"card\"><h2>Cesium 3D 地形（Quantized-Mesh 1.0）</h2><table><thead><tr><th>地形集</th><th>CesiumTerrainProvider 地址</th><th>描述文件</th></tr></thead><tbody>{terrain_rows}</tbody></table></div>\
</div></body></html>",
        wmts = escape_xml(&wmts_url),
    );
    Html(html).into_response()
}

async fn tile_handler(
    State(state): State<HttpState>,
    Path((ds, z, x, y_raw)): Path<(String, u8, u32, String)>,
) -> Response {
    let Ok(y) = y_raw.split('.').next().unwrap_or("").parse::<u32>() else {
        return (StatusCode::BAD_REQUEST, "invalid y").into_response();
    };

    match state.readers.get_tile(&ds, z, x, y).await {
        Ok(TileLookup::Found(bytes)) => {
            let mime = sniff(&bytes).map_or("application/octet-stream", |f| f.mime());
            let mut headers = HeaderMap::new();
            if let Ok(v) = HeaderValue::from_str(mime) {
                headers.insert(header::CONTENT_TYPE, v);
            }
            headers.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("max-age=86400"),
            );
            (StatusCode::OK, headers, bytes).into_response()
        }
        Ok(TileLookup::Empty) => {
            let mut headers = HeaderMap::new();
            headers.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("max-age=86400"),
            );
            (StatusCode::NO_CONTENT, headers).into_response()
        }
        Ok(TileLookup::NotFound) => (StatusCode::NOT_FOUND, "not found").into_response(),
        Err(e) if e.code == ErrorCode::NotFound => {
            (StatusCode::NOT_FOUND, e.message).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.message).into_response(),
    }
}

async fn terrain_layer_handler(
    State(state): State<HttpState>,
    Path(ds_id): Path<String>,
) -> Response {
    let ds = match get_dataset(&state.catalog, &ds_id).await {
        Ok(d) if d.kind == DatasetKind::Terrain => d,
        Ok(_) => return (StatusCode::NOT_FOUND, "not a terrain dataset").into_response(),
        Err(e) if e.code == ErrorCode::NotFound => {
            return (StatusCode::NOT_FOUND, "dataset not found").into_response();
        }
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.message).into_response(),
    };

    let layer_path = std::path::PathBuf::from(&ds.path).join("layer.json");
    match tokio::fs::read(&layer_path).await {
        Ok(bytes) => {
            let mut headers = HeaderMap::new();
            headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json; charset=utf-8"),
            );
            headers.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("max-age=3600"),
            );
            (StatusCode::OK, headers, bytes).into_response()
        }
        Err(_) => (StatusCode::NOT_FOUND, "layer.json not found").into_response(),
    }
}

async fn terrain_tile_handler(
    State(state): State<HttpState>,
    Path((ds_id, z, x, y_raw)): Path<(String, u8, u32, String)>,
) -> Response {
    let Ok(y) = y_raw.split('.').next().unwrap_or("").parse::<u32>() else {
        return (StatusCode::BAD_REQUEST, "invalid y").into_response();
    };
    let ds = match get_dataset(&state.catalog, &ds_id).await {
        Ok(d) if d.kind == DatasetKind::Terrain => d,
        Ok(_) => return (StatusCode::NOT_FOUND, "not a terrain dataset").into_response(),
        Err(e) if e.code == ErrorCode::NotFound => {
            return (StatusCode::NOT_FOUND, "dataset not found").into_response();
        }
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.message).into_response(),
    };

    let tile_path = std::path::PathBuf::from(&ds.path)
        .join(z.to_string())
        .join(x.to_string())
        .join(format!("{y}.terrain"));

    match tokio::fs::read(&tile_path).await {
        Ok(bytes) => {
            let mut headers = HeaderMap::new();
            headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static(
                    "application/vnd.quantized-mesh;extensions=octvertexnormals",
                ),
            );
            if bytes.len() >= 2 && bytes[0] == 0x1f && bytes[1] == 0x8b {
                headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
            }
            headers.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("max-age=86400"),
            );
            (StatusCode::OK, headers, bytes).into_response()
        }
        Err(_) => (StatusCode::NOT_FOUND, "terrain tile not found").into_response(),
    }
}

async fn tilejson_handler(
    State(state): State<HttpState>,
    Path(ds_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let ds = match get_dataset(&state.catalog, &ds_id).await {
        Ok(d) => d,
        Err(e) if e.code == ErrorCode::NotFound => {
            return (StatusCode::NOT_FOUND, "dataset not found").into_response();
        }
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.message).into_response(),
    };

    let base = resolve_base_url(&headers);
    let bounds = ds.bounds.unwrap_or([-180.0, -85.0511, 180.0, 85.0511]);
    let minzoom = ds.min_zoom.unwrap_or(0);
    let maxzoom = ds.max_zoom.unwrap_or(18);
    let center_lng = f64::midpoint(bounds[0], bounds[2]);
    let center_lat = f64::midpoint(bounds[1], bounds[3]);
    let center_z = minzoom.midpoint(maxzoom);

    let payload = serde_json::json!({
        "tilejson": "3.0.0",
        "name": ds.title,
        "scheme": "xyz",
        "tiles": [format!("{base}/tiles/{}/{{z}}/{{x}}/{{y}}", ds.id)],
        "minzoom": minzoom,
        "maxzoom": maxzoom,
        "bounds": bounds,
        "center": [center_lng, center_lat, center_z],
        "attribution": ds.attribution.unwrap_or_default(),
    });

    let mut resp_headers = HeaderMap::new();
    resp_headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    (StatusCode::OK, resp_headers, payload.to_string()).into_response()
}

fn dataset_wmts_mime(ds: &DatasetInfo) -> &'static str {
    match ds.format.as_deref().map(str::to_ascii_lowercase).as_deref() {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        _ => "image/png",
    }
}

async fn wmts_handler(State(state): State<HttpState>, headers: HeaderMap) -> Response {
    let base = resolve_base_url(&headers);
    let datasets: Vec<DatasetInfo> = list_datasets(&state.catalog, Some(DatasetKind::Tiles))
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|d| d.exists)
        .collect();

    let max_z = datasets
        .iter()
        .filter_map(|d| d.max_zoom)
        .max()
        .unwrap_or(18)
        .min(22);

    let mut xml = String::with_capacity(4096);
    xml.push_str(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<Capabilities xmlns=\"http://www.opengis.net/wmts/1.0\" \
xmlns:ows=\"http://www.opengis.net/ows/1.1\" \
xmlns:xlink=\"http://www.w3.org/1999/xlink\" \
version=\"1.0.0\">\n\
  <ows:ServiceIdentification>\n\
    <ows:Title>麻雀地图工具箱本地瓦片服务</ows:Title>\n\
    <ows:ServiceType>OGC WMTS</ows:ServiceType>\n\
    <ows:ServiceTypeVersion>1.0.0</ows:ServiceTypeVersion>\n\
  </ows:ServiceIdentification>\n\
  <Contents>\n",
    );

    for ds in &datasets {
        let [w, s, e, n] = ds.bounds.unwrap_or([-180.0, -85.0511, 180.0, 85.0511]);
        let mime = dataset_wmts_mime(ds);
        let template = format!(
            "{base}/tiles/{}/{{TileMatrix}}/{{TileCol}}/{{TileRow}}",
            ds.id
        );
        let _ = write!(
            xml,
            "    <Layer>\n\
      <ows:Title>{title}</ows:Title>\n\
      <ows:Identifier>{id}</ows:Identifier>\n\
      <ows:WGS84BoundingBox>\n\
        <ows:LowerCorner>{w:.6} {s:.6}</ows:LowerCorner>\n\
        <ows:UpperCorner>{e:.6} {n:.6}</ows:UpperCorner>\n\
      </ows:WGS84BoundingBox>\n\
      <Style isDefault=\"true\"><ows:Identifier>default</ows:Identifier></Style>\n\
      <Format>{mime}</Format>\n\
      <TileMatrixSetLink><TileMatrixSet>GoogleMapsCompatible</TileMatrixSet></TileMatrixSetLink>\n\
      <ResourceURL format=\"{mime}\" resourceType=\"tile\" template=\"{template}\"/>\n\
    </Layer>\n",
            title = escape_xml(&ds.title),
            id = escape_xml(&ds.id),
            template = escape_xml(&template),
        );
    }

    xml.push_str(
        "    <TileMatrixSet>\n\
      <ows:Identifier>GoogleMapsCompatible</ows:Identifier>\n\
      <ows:SupportedCRS>urn:ogc:def:crs:EPSG::3857</ows:SupportedCRS>\n",
    );

    for z in 0..=max_z {
        let matrix = 1u64 << u32::from(z);
        let scale = WMTS_Z0_SCALE_DENOM / (matrix as f64);
        let _ = write!(
            xml,
            "      <TileMatrix>\n\
        <ows:Identifier>{z}</ows:Identifier>\n\
        <ScaleDenominator>{scale:.10}</ScaleDenominator>\n\
        <TopLeftCorner>-{WEBMERCATOR_MAX_EXTENT:.7} {WEBMERCATOR_MAX_EXTENT:.7}</TopLeftCorner>\n\
        <TileWidth>256</TileWidth>\n\
        <TileHeight>256</TileHeight>\n\
        <MatrixWidth>{matrix}</MatrixWidth>\n\
        <MatrixHeight>{matrix}</MatrixHeight>\n\
      </TileMatrix>\n",
        );
    }

    xml.push_str("    </TileMatrixSet>\n  </Contents>\n</Capabilities>\n");

    let mut resp_headers = HeaderMap::new();
    resp_headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/xml; charset=utf-8"),
    );
    (StatusCode::OK, resp_headers, xml).into_response()
}

/// 探测本机首选局域网 IPv4 地址（不发送网络包，仅借内核路由表查询本地出口地址）。
fn detect_lan_ipv4() -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0")
        && sock.connect("8.8.8.8:80").is_ok()
        && let Ok(local) = sock.local_addr()
        && let IpAddr::V4(v4) = local.ip()
        && !v4.is_loopback()
        && !v4.is_unspecified()
    {
        out.push(v4.to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use smk_core::{Datum, now_ms};
    use smk_tiles::insert_dataset;

    #[tokio::test]
    async fn local_http_server_serves_xyz_tilejson_wmts_and_stops_cleanly() {
        let dir = tempfile::tempdir().expect("tempdir");
        let catalog = Catalog::open(&dir.path().join("catalog.sqlite")).expect("catalog");
        let tile_root = dir.path().join("demo_tiles");
        std::fs::create_dir_all(tile_root.join("2").join("3")).expect("mkdir");
        // 写入 1x1 合法 PNG 瓦片
        let png_bytes: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        std::fs::write(tile_root.join("2").join("3").join("1.png"), png_bytes).expect("write");

        let ds = DatasetInfo {
            id: "ds-http-1".to_owned(),
            kind: DatasetKind::Tiles,
            title: "测试离线影像".to_owned(),
            path: tile_root.to_string_lossy().into_owned(),
            exists: true,
            bytes: png_bytes.len() as u64,
            min_zoom: Some(2),
            max_zoom: Some(2),
            bounds: Some([90.0, 0.0, 180.0, 66.5]),
            format: Some("png".to_owned()),
            source_id: Some("google-satellite".to_owned()),
            datum: Some(Datum::Wgs84),
            tile_layout: None,
            attribution: Some("Test".to_owned()),
            created_at: now_ms(),
        };
        insert_dataset(&catalog, &ds).await.expect("insert");

        // 同时注册一个 Cesium Quantized-Mesh 1.0 3D 地形数据集
        let terrain_root = dir.path().join("demo_terrain");
        std::fs::create_dir_all(terrain_root.join("0").join("1")).expect("mkdir terrain");
        std::fs::write(
            terrain_root.join("layer.json"),
            r#"{"format":"quantized-mesh-1.0","projection":"EPSG:4326","scheme":"tms"}"#,
        )
        .expect("write layer.json");
        let fake_gz_terrain: &[u8] = &[0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00];
        std::fs::write(
            terrain_root.join("0").join("1").join("0.terrain"),
            fake_gz_terrain,
        )
        .expect("write terrain");
        let terrain_ds = DatasetInfo {
            id: "ds-terrain-1".to_owned(),
            kind: DatasetKind::Terrain,
            title: "测试 Cesium 3D 地形".to_owned(),
            path: terrain_root.to_string_lossy().into_owned(),
            exists: true,
            bytes: fake_gz_terrain.len() as u64,
            min_zoom: Some(0),
            max_zoom: Some(10),
            bounds: Some([115.0, 39.0, 117.0, 41.0]),
            format: Some("quantized-mesh-1.0".to_owned()),
            source_id: Some("aws-terrarium".to_owned()),
            datum: Some(Datum::Wgs84),
            tile_layout: None,
            attribution: Some("Mapzen".to_owned()),
            created_at: now_ms(),
        };
        insert_dataset(&catalog, &terrain_ds)
            .await
            .expect("insert terrain");

        let readers = TileReaders::new(catalog.clone());
        let server = LocalTileServer::new(catalog, readers);
        let st = server.start(0, false).await.expect("start server");
        assert!(st.running);
        assert!(st.port > 0);

        let client = reqwest::Client::builder()
            .no_gzip()
            .build()
            .expect("client");
        let health = client
            .get(format!("{}/health", st.local_url))
            .send()
            .await
            .expect("health");
        assert_eq!(health.status(), 200);
        assert_eq!(health.text().await.expect("text"), "ok");

        let tile_resp = client
            .get(format!("{}/tiles/ds-http-1/2/3/1.png", st.local_url))
            .send()
            .await
            .expect("tile");
        assert_eq!(tile_resp.status(), 200);
        assert_eq!(
            tile_resp
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok()),
            Some("image/png")
        );
        assert_eq!(tile_resp.bytes().await.expect("bytes").as_ref(), png_bytes);

        let layer_resp = client
            .get(format!("{}/terrain/ds-terrain-1/layer.json", st.local_url))
            .send()
            .await
            .expect("layer.json");
        assert_eq!(layer_resp.status(), 200);
        let layer_json: serde_json::Value =
            serde_json::from_str(&layer_resp.text().await.expect("layer text")).expect("json");
        assert_eq!(layer_json["format"], "quantized-mesh-1.0");

        let terrain_resp = client
            .get(format!(
                "{}/terrain/ds-terrain-1/0/1/0.terrain?v=1.1.0",
                st.local_url
            ))
            .send()
            .await
            .expect("terrain tile");
        assert_eq!(terrain_resp.status(), 200);
        assert_eq!(
            terrain_resp
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok()),
            Some("application/vnd.quantized-mesh;extensions=octvertexnormals")
        );
        assert_eq!(
            terrain_resp
                .headers()
                .get("content-encoding")
                .and_then(|v| v.to_str().ok()),
            Some("gzip")
        );

        let tj_text = client
            .get(format!("{}/tiles/ds-http-1/tilejson.json", st.local_url))
            .send()
            .await
            .expect("tilejson")
            .text()
            .await
            .expect("text");
        let tj: serde_json::Value = serde_json::from_str(&tj_text).expect("json");
        assert_eq!(tj["tilejson"], "3.0.0");
        assert_eq!(tj["name"], "测试离线影像");

        let wmts = client
            .get(format!("{}/wmts/1.0.0/WMTSCapabilities.xml", st.local_url))
            .send()
            .await
            .expect("wmts")
            .text()
            .await
            .expect("xml");
        assert!(wmts.contains("<ows:Identifier>ds-http-1</ows:Identifier>"));
        assert!(wmts.contains("GoogleMapsCompatible"));

        let index = client
            .get(format!("{}/", st.local_url))
            .send()
            .await
            .expect("index")
            .text()
            .await
            .expect("html");
        assert!(index.contains("测试离线影像"));

        let bound_port = st.port;
        server.stop().await;
        assert!(!server.status().running);

        // 验证端口已被释放
        let rebind = TcpListener::bind(format!("127.0.0.1:{bound_port}")).await;
        assert!(rebind.is_ok(), "停止服务后端口应立即释放");
    }
}
