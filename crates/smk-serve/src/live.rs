//! `/live/:source/:z/:x/:y` 在线图源代理与按字节计容的 LRU 内存缓存。

use crate::protocol::{Params, ProtoRequest, ProtoResponse, Route};
use bytes::Bytes;
use http::{HeaderMap, HeaderValue, StatusCode};
use lru::LruCache;
use parking_lot::Mutex;
use smk_core::{Settings, redact_url};
use smk_geo::TileCoord;
use smk_net::{FetchOutcome, HttpPool, sniff};
use smk_tiles::{CredStore, SourceRegistry};
use std::num::NonZeroUsize;
use std::sync::Arc;
use tokio::sync::{Semaphore, watch};
use tokio_util::sync::CancellationToken;

const LIVE_CONCURRENCY: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CacheKey {
    source_id: String,
    z: u8,
    x: u32,
    y: u32,
}

#[derive(Debug, Clone)]
struct CachedTile {
    bytes: Bytes,
    mime: String,
}

/// 按字节上限驱逐的在线瓦片内存 LRU 缓存。
#[derive(Clone)]
pub struct LiveTileCache {
    inner: Arc<Mutex<CacheState>>,
}

struct CacheState {
    lru: LruCache<CacheKey, CachedTile>,
    used_bytes: usize,
    max_bytes: usize,
}

impl LiveTileCache {
    /// 创建指定 MB 上限的 LRU 缓存。
    #[must_use]
    pub fn new(max_mb: u32) -> Self {
        let cap = NonZeroUsize::new(100_000).expect("non-zero");
        let max_bytes = (max_mb.max(1) as usize) * 1024 * 1024;
        Self {
            inner: Arc::new(Mutex::new(CacheState {
                lru: LruCache::new(cap),
                used_bytes: 0,
                max_bytes,
            })),
        }
    }

    /// 调整最大字节容量并按需驱逐旧条目。
    pub fn set_max_mb(&self, max_mb: u32) {
        let mut st = self.inner.lock();
        st.max_bytes = (max_mb.max(1) as usize) * 1024 * 1024;
        evict_if_needed(&mut st);
    }

    fn get(&self, key: &CacheKey) -> Option<CachedTile> {
        self.inner.lock().lru.get(key).cloned()
    }

    fn put(&self, key: CacheKey, val: CachedTile) {
        let mut st = self.inner.lock();
        let entry_size = val.bytes.len();
        if entry_size > st.max_bytes {
            return;
        }
        if let Some(old) = st.lru.put(key, val) {
            st.used_bytes = st.used_bytes.saturating_sub(old.bytes.len());
        }
        st.used_bytes = st.used_bytes.saturating_add(entry_size);
        evict_if_needed(&mut st);
    }
}

fn evict_if_needed(st: &mut CacheState) {
    while st.used_bytes > st.max_bytes {
        let Some((_, popped)) = st.lru.pop_lru() else {
            break;
        };
        st.used_bytes = st.used_bytes.saturating_sub(popped.bytes.len());
    }
}

/// `/live/:source/:z/:x/:y` 路由处理器。
pub struct LiveProxyRoute {
    sources: SourceRegistry,
    creds: CredStore,
    http: HttpPool,
    cache: LiveTileCache,
    sem: Arc<Semaphore>,
}

impl LiveProxyRoute {
    /// 构建在线代理路由，并监听设置中 `preview.cacheMb` 变化。
    #[must_use]
    pub fn new(
        sources: SourceRegistry,
        creds: CredStore,
        http: HttpPool,
        cache: LiveTileCache,
        mut settings: watch::Receiver<Arc<Settings>>,
    ) -> Self {
        let cache_c = cache.clone();
        tokio::spawn(async move {
            let mut last_mb = settings.borrow().preview.cache_mb;
            while settings.changed().await.is_ok() {
                let cur = settings.borrow().preview.cache_mb;
                if cur != last_mb {
                    last_mb = cur;
                    cache_c.set_max_mb(cur);
                }
            }
        });

        Self {
            sources,
            creds,
            http,
            cache,
            sem: Arc::new(Semaphore::new(LIVE_CONCURRENCY)),
        }
    }
}

#[async_trait::async_trait]
impl Route for LiveProxyRoute {
    async fn handle(&self, _req: &ProtoRequest, params: &Params) -> ProtoResponse {
        let Some(source_id) = params.get("source") else {
            return ProtoResponse::text(StatusCode::BAD_REQUEST, "missing source");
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

        let key = CacheKey {
            source_id: source_id.to_owned(),
            z,
            x,
            y,
        };
        if let Some(hit) = self.cache.get(&key) {
            let mut headers = HeaderMap::new();
            if let Ok(v) = HeaderValue::from_str(&hit.mime) {
                headers.insert(http::header::CONTENT_TYPE, v);
            }
            headers.insert(
                http::header::CACHE_CONTROL,
                HeaderValue::from_static("max-age=300"),
            );
            return ProtoResponse {
                status: StatusCode::OK,
                headers,
                body: hit.bytes,
            };
        }

        let Some(def) = self.sources.get(source_id) else {
            return ProtoResponse::text(StatusCode::NOT_FOUND, "图源不存在");
        };
        if z < def.zoom[0] || z > def.zoom[1] {
            return ProtoResponse {
                status: StatusCode::NO_CONTENT,
                headers: HeaderMap::new(),
                body: Bytes::new(),
            };
        }

        let tpl = match def.compile_template() {
            Ok(t) => t,
            Err(e) => return ProtoResponse::text(StatusCode::BAD_GATEWAY, &e.message),
        };
        let cred_val = if tpl.needs_key() {
            let Some(cred_name) = def.auth.as_ref().and_then(|a| a.credential.as_deref()) else {
                return ProtoResponse::text(StatusCode::BAD_GATEWAY, "图源缺少凭据配置");
            };
            let Some(secret) = self.creds.get(cred_name) else {
                return ProtoResponse::text(
                    StatusCode::BAD_GATEWAY,
                    &format!("未配置凭据: {cred_name}"),
                );
            };
            Some(secret)
        } else {
            None
        };

        let mut url = String::with_capacity(128);
        if let Err(e) = tpl.render(
            TileCoord { z, x, y },
            &def.subdomains,
            cred_val.as_deref(),
            &mut url,
        ) {
            return ProtoResponse::text(StatusCode::BAD_GATEWAY, &e.message);
        }

        let Ok(_permit) = self.sem.acquire().await else {
            return ProtoResponse::text(StatusCode::BAD_GATEWAY, "semaphore closed");
        };

        let headers_req = def.header_map();
        let cancel = CancellationToken::new();
        let redacted = redact_url(&url);

        match self.http.fetch(&url, &headers_req, &cancel).await {
            FetchOutcome::Ok {
                bytes,
                content_type,
                ..
            } => {
                let mime = sniff(&bytes)
                    .map(|f| f.mime().to_owned())
                    .or(content_type)
                    .unwrap_or_else(|| "image/png".to_owned());
                self.cache.put(
                    key,
                    CachedTile {
                        bytes: bytes.clone(),
                        mime: mime.clone(),
                    },
                );
                let mut headers = HeaderMap::new();
                if let Ok(v) = HeaderValue::from_str(&mime) {
                    headers.insert(http::header::CONTENT_TYPE, v);
                }
                headers.insert(
                    http::header::CACHE_CONTROL,
                    HeaderValue::from_static("max-age=300"),
                );
                ProtoResponse {
                    status: StatusCode::OK,
                    headers,
                    body: bytes,
                }
            }
            FetchOutcome::Empty { .. } => ProtoResponse {
                status: StatusCode::NO_CONTENT,
                headers: HeaderMap::new(),
                body: Bytes::new(),
            },
            FetchOutcome::Denied { status } => {
                tracing::warn!(source = source_id, z, x, y, status, url = %redacted, "在线预览瓦片上游鉴权拒绝");
                ProtoResponse::text(
                    StatusCode::BAD_GATEWAY,
                    &format!("上游鉴权拒绝 HTTP {status}: {redacted}"),
                )
            }
            FetchOutcome::Blocked { reason }
            | FetchOutcome::Retryable { reason, .. }
            | FetchOutcome::TileFailed { reason } => {
                tracing::warn!(source = source_id, z, x, y, %reason, url = %redacted, "在线预览瓦片拉取失败");
                ProtoResponse::text(
                    StatusCode::BAD_GATEWAY,
                    &format!("拉取失败 ({reason}): {redacted}"),
                )
            }
        }
    }
}
