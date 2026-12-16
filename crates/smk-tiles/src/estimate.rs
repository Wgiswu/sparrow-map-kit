//! 下载范围估算与抽样统计（带 32 条 LRU 缓存）。

use crate::creds::CredStore;
use crate::sources::SourceDef;
use lru::LruCache;
use parking_lot::Mutex;
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use serde::{Deserialize, Serialize};
use smk_core::{AppError, ErrorCode, redact_url};
use smk_geo::{AreaSpec, TileCoord, TileMatrixSet, cover_area_zooms};
use smk_net::{FetchOutcome, HttpPool};
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use xxhash_rust::xxh3::xxh3_64;

const CACHE_CAP: usize = 32;
const SAMPLE_PER_ZOOM: u64 = 6;
const SAMPLE_CONCURRENCY: usize = 12;
const MAX_SAMPLED_ZOOMS: usize = 6;

/// 单个缩放级别的估算明细。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct ZoomEstimate {
    /// 缩放级别
    pub z: u8,
    /// 瓦片总数
    pub tiles: u64,
    /// 实际抽样请求数
    pub sampled: u32,
    /// 抽样成功（非失败）数量
    pub sample_ok: u32,
    /// 平均非空瓦片大小（字节）
    pub avg_bytes: Option<f64>,
    /// 空瓦片比例 `[0.0, 1.0]`
    pub empty_ratio: Option<f64>,
}

/// 区域下载估算总结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct EstimateResult {
    /// 分级别统计
    pub per_zoom: Vec<ZoomEstimate>,
    /// 总瓦片数
    pub total_tiles: u64,
    /// 预计总字节数
    pub est_bytes: Option<u64>,
    /// 预计耗时（秒）
    pub est_secs: Option<u64>,
    /// 覆盖计算耗时（毫秒）
    pub cover_ms: u64,
    /// 提示与警告列表
    pub warnings: Vec<String>,
}

/// 估算结果内存 LRU 缓存（最近 32 次）。
#[derive(Clone, Debug)]
pub struct EstimateCache {
    inner: Arc<Mutex<LruCache<u64, EstimateResult>>>,
}

impl Default for EstimateCache {
    fn default() -> Self {
        Self::new()
    }
}

impl EstimateCache {
    /// 创建容量为 32 的估算缓存。
    #[must_use]
    pub fn new() -> Self {
        let cap = NonZeroUsize::new(CACHE_CAP).expect("non-zero cache capacity");
        Self {
            inner: Arc::new(Mutex::new(LruCache::new(cap))),
        }
    }

    fn cache_key(source_id: &str, area: &AreaSpec, zooms: &[u8], sample: bool) -> u64 {
        let payload = serde_json::json!({
            "s": source_id,
            "a": area,
            "z": zooms,
            "sample": sample,
        });
        let raw = payload.to_string();
        xxh3_64(raw.as_bytes())
    }
}

/// 计算指定图源、区域和缩放级别的瓦片覆盖数，并在 `sample == true` 时抽样测速估算大小与耗时。
pub async fn cover_estimate(
    source: &SourceDef,
    area: &AreaSpec,
    zooms: &[u8],
    sample: bool,
    http: &HttpPool,
    creds: &CredStore,
    cache: Option<&EstimateCache>,
    effective_concurrency: u32,
) -> Result<EstimateResult, AppError> {
    let mut normalized_zooms = zooms.to_vec();
    normalized_zooms.sort_unstable();
    normalized_zooms.dedup();

    if let Some(c) = cache {
        let key = EstimateCache::cache_key(&source.id, area, &normalized_zooms, sample);
        if let Some(hit) = c.inner.lock().get(&key).cloned() {
            return Ok(hit);
        }
    }

    let mut warnings = Vec::new();

    let mut valid_zooms = Vec::new();
    for &z in &normalized_zooms {
        if z < source.zoom[0] || z > source.zoom[1] {
            warnings.push(format!(
                "z{z} 超出图源级别范围 [{}, {}]，已忽略",
                source.zoom[0], source.zoom[1]
            ));
        } else {
            valid_zooms.push(z);
        }
    }

    let tms = TileMatrixSet::get(source.tms);
    let area_owned = area.clone();
    let source_datum = source.datum;
    let zooms_for_cover = valid_zooms.clone();

    let cover_start = Instant::now();
    let spans_list = tokio::task::spawn_blocking(move || {
        cover_area_zooms(&area_owned, tms, source_datum, &zooms_for_cover)
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))?
    .map_err(AppError::from)?;
    let cover_ms = u64::try_from(cover_start.elapsed().as_millis()).unwrap_or(u64::MAX);

    let total_tiles: u64 = spans_list.iter().map(smk_geo::RowSpans::count).sum();
    if total_tiles > 50_000_000 {
        warnings.push("数量巨大，建议缩小范围或级别".to_owned());
    }

    let mut per_zoom: Vec<ZoomEstimate> = spans_list
        .iter()
        .map(|s| ZoomEstimate {
            z: s.z,
            tiles: s.count(),
            sampled: 0,
            sample_ok: 0,
            avg_bytes: None,
            empty_ratio: None,
        })
        .collect();

    let mut all_latencies_ms: Vec<u32> = Vec::new();
    let mut saw_denied = false;

    if sample && total_tiles > 0 {
        let tpl = source.compile_template()?;
        let cred_val = if tpl.needs_key() {
            let name = source
                .auth
                .as_ref()
                .and_then(|a| a.credential.as_deref())
                .ok_or_else(|| AppError::new(ErrorCode::CredentialMissing, "图源缺少凭据配置"))?;
            let secret = creds.get(name).ok_or_else(|| {
                AppError::new(
                    ErrorCode::CredentialMissing,
                    format!("请先配置凭据: {name}"),
                )
            })?;
            Some(secret)
        } else {
            None
        };

        let headers = source.header_map();
        let sampled_zoom_indices = select_sample_zoom_indices(spans_list.len(), MAX_SAMPLED_ZOOMS);
        let mut jobs = Vec::new();
        for zi in sampled_zoom_indices {
            let spans = &spans_list[zi];
            let cnt = spans.count();
            if cnt == 0 {
                continue;
            }
            let take_n = cnt.min(SAMPLE_PER_ZOOM) as usize;
            let mut rng = StdRng::seed_from_u64(u64::from(spans.z));
            let mut picked_indices = Vec::with_capacity(take_n);
            if cnt <= SAMPLE_PER_ZOOM {
                picked_indices.extend(0..cnt);
            } else {
                while picked_indices.len() < take_n {
                    let idx = rng.random_range(0..cnt);
                    if !picked_indices.contains(&idx) {
                        picked_indices.push(idx);
                    }
                }
            }
            for idx in picked_indices {
                if let Some((x, y)) = spans.coord_of(idx) {
                    let mut url = String::with_capacity(128);
                    tpl.render(
                        TileCoord { z: spans.z, x, y },
                        &source.subdomains,
                        cred_val.as_deref(),
                        &mut url,
                    )?;
                    jobs.push((zi, url));
                }
            }
        }

        let sem = Arc::new(Semaphore::new(SAMPLE_CONCURRENCY));
        let cancel = CancellationToken::new();
        let headers = Arc::new(headers);
        let mut join_set = JoinSet::new();

        for (zi, url) in jobs {
            let sem_c = Arc::clone(&sem);
            let http_c = http.clone();
            let hdr_c = Arc::clone(&headers);
            let cancel_c = cancel.child_token();
            join_set.spawn(async move {
                let Ok(_permit) = sem_c.acquire().await else {
                    return (
                        zi,
                        FetchOutcome::Retryable {
                            reason: "closed".to_owned(),
                            retry_after: None,
                        },
                    );
                };
                let res = tokio::time::timeout(
                    Duration::from_secs(8),
                    http_c.fetch(&url, &hdr_c, &cancel_c),
                )
                .await;
                match res {
                    Ok(out) => (zi, out),
                    Err(_) => (
                        zi,
                        FetchOutcome::Retryable {
                            reason: format!("抽样超时: {}", redact_url(&url)),
                            retry_after: None,
                        },
                    ),
                }
            });
        }

        let mut per_bytes: Vec<Vec<u64>> = vec![Vec::new(); per_zoom.len()];
        let mut per_empty: Vec<u32> = vec![0; per_zoom.len()];

        let collect_res = tokio::time::timeout(Duration::from_secs(12), async {
            while let Some(joined) = join_set.join_next().await {
                if let Ok((zi, out)) = joined {
                    per_zoom[zi].sampled += 1;
                    match out {
                        FetchOutcome::Ok { bytes, millis, .. } => {
                            per_zoom[zi].sample_ok += 1;
                            per_bytes[zi].push(bytes.len() as u64);
                            all_latencies_ms.push(millis.max(1));
                        }
                        FetchOutcome::Empty { .. } => {
                            per_zoom[zi].sample_ok += 1;
                            per_empty[zi] += 1;
                        }
                        FetchOutcome::Denied { .. } | FetchOutcome::Blocked { .. } => {
                            saw_denied = true;
                        }
                        FetchOutcome::Retryable { .. } | FetchOutcome::TileFailed { .. } => {}
                    }
                }
            }
        })
        .await;

        if collect_res.is_err() {
            cancel.cancel();
            join_set.abort_all();
            warnings.push("部分抽样请求超时，已基于已返回样本完成估算".to_owned());
        }

        for (zi, est) in per_zoom.iter_mut().enumerate() {
            if est.sample_ok > 0 {
                let empty_r = f64::from(per_empty[zi]) / f64::from(est.sample_ok);
                est.empty_ratio = Some(empty_r);
                if per_bytes[zi].is_empty() {
                    est.avg_bytes = Some(0.0);
                } else {
                    let sum: u64 = per_bytes[zi].iter().sum();
                    est.avg_bytes = Some(sum as f64 / per_bytes[zi].len() as f64);
                }
            }
        }
    }

    if saw_denied {
        warnings.push("抽样出现 401/403，请检查 key 或代理".to_owned());
    }

    // 邻近级别填充缺失样本并汇总 est_bytes
    let mut est_bytes_sum = 0.0f64;
    let mut has_any_bytes = false;
    for i in 0..per_zoom.len() {
        let (avg_b, empty_r) = match (per_zoom[i].avg_bytes, per_zoom[i].empty_ratio) {
            (Some(a), Some(e)) => (Some(a), Some(e)),
            _ => find_neighbor_stats(&per_zoom, i),
        };
        if let (Some(a), Some(e)) = (avg_b, empty_r) {
            has_any_bytes = true;
            est_bytes_sum += (per_zoom[i].tiles as f64) * a * (1.0 - e);
        }
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let est_bytes = if has_any_bytes {
        Some(est_bytes_sum.round() as u64)
    } else {
        None
    };

    let est_secs = if total_tiles == 0 {
        Some(0)
    } else if !all_latencies_ms.is_empty() && effective_concurrency > 0 {
        all_latencies_ms.sort_unstable();
        let med_ms = f64::from(all_latencies_ms[all_latencies_ms.len() / 2]).max(1.0);
        let mut rate = f64::from(effective_concurrency) * 1000.0 / med_ms * 0.85;
        if source.limits.qps > 0 {
            rate = rate.min(f64::from(source.limits.qps));
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        if rate > 0.0 {
            Some(((total_tiles as f64) / rate).ceil().max(1.0) as u64)
        } else {
            None
        }
    } else {
        None
    };

    let res = EstimateResult {
        per_zoom,
        total_tiles,
        est_bytes,
        est_secs,
        cover_ms,
        warnings,
    };

    if let Some(c) = cache {
        let key = EstimateCache::cache_key(&source.id, area, &normalized_zooms, sample);
        c.inner.lock().put(key, res.clone());
    }

    Ok(res)
}

fn select_sample_zoom_indices(len: usize, max_zooms: usize) -> Vec<usize> {
    if len <= max_zooms {
        return (0..len).collect();
    }
    let mut picked = Vec::with_capacity(max_zooms);
    picked.push(0);
    // 优先覆盖瓦片占比最大的最高 3 个级别
    for idx in len.saturating_sub(3)..len {
        picked.push(idx);
    }
    let remain = max_zooms.saturating_sub(picked.len());
    if remain > 0 && len > 4 {
        let span = len - 4;
        for step in 1..=remain {
            let idx = (step * span) / (remain + 1);
            if idx > 0 && idx < len - 3 {
                picked.push(idx);
            }
        }
    }
    picked.sort_unstable();
    picked.dedup();
    picked
}

fn find_neighbor_stats(per_zoom: &[ZoomEstimate], idx: usize) -> (Option<f64>, Option<f64>) {
    for dist in 1..per_zoom.len() {
        if let Some(prev) = idx.checked_sub(dist)
            && let (Some(a), Some(e)) = (per_zoom[prev].avg_bytes, per_zoom[prev].empty_ratio)
        {
            return (Some(a), Some(e));
        }
        if let Some(next) = per_zoom.get(idx + dist)
            && let (Some(a), Some(e)) = (next.avg_bytes, next.empty_ratio)
        {
            return (Some(a), Some(e));
        }
    }
    (None, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use smk_core::{Datum, Settings};
    use smk_geo::types::MultiPolygonDto;
    use smk_testkit::{MockConfig, MockServer};

    #[tokio::test]
    async fn estimate_samples_mock_and_hits_cache() {
        let mock = MockServer::start(MockConfig::default()).await;
        let toml_str = format!(
            r#"
            id = "mock-est"
            name = "MockEst"
            url = "{}"
            zoom = [0, 12]
            "#,
            mock.url_template()
        );
        let source = SourceDef::from_toml_str(&toml_str).expect("parse");
        let area = AreaSpec {
            geometry: MultiPolygonDto {
                polygons: vec![vec![vec![
                    [116.3, 39.8],
                    [116.5, 39.8],
                    [116.5, 40.0],
                    [116.3, 40.0],
                    [116.3, 39.8],
                ]]],
            },
            datum: Datum::Wgs84,
            buffer_tiles: 0,
            label: None,
        };
        let http = HttpPool::from_settings(&Settings::default()).expect("http");
        let creds = CredStore::in_memory();
        let cache = EstimateCache::new();

        let res1 = cover_estimate(
            &source,
            &area,
            &[10, 11],
            true,
            &http,
            &creds,
            Some(&cache),
            16,
        )
        .await
        .expect("est1");
        assert!(res1.total_tiles > 0);
        assert!(res1.est_bytes.is_some());

        let t0 = Instant::now();
        let res2 = cover_estimate(
            &source,
            &area,
            &[10, 11],
            true,
            &http,
            &creds,
            Some(&cache),
            16,
        )
        .await
        .expect("est2");
        assert!(t0.elapsed() < Duration::from_millis(5));
        assert_eq!(res1.total_tiles, res2.total_tiles);
    }

    #[test]
    fn select_sample_zoom_indices_caps_and_keeps_top_zooms() {
        assert_eq!(select_sample_zoom_indices(4, 6), vec![0, 1, 2, 3]);
        let picked = select_sample_zoom_indices(15, 6);
        assert_eq!(picked.len(), 6);
        assert_eq!(picked[0], 0);
        assert_eq!(&picked[picked.len() - 3..], &[12, 13, 14]);
    }
}
