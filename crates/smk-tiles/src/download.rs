//! 瓦片下载作业流水线、断点续传、AuthGuard、AIMD、图像转码、目录存储与失败重试。

use crate::creds::CredStore;
use crate::datasets::{DatasetInfo, DatasetKind, insert_dataset, update_dataset};
use crate::dir_store::{
    DirTileWrite, DirWriterMsg, DirectoryMetadata, DirectoryWriter, TileOutputFormat,
    TileStorageMode, count_directory_failed, count_directory_tiles_and_bytes,
    open_directory_writer, pick_unique_output_path_excluding, rebuild_directory_done,
    sanitize_output_name, transcode_tile_bytes, write_directory_metadata,
};
use crate::sources::{SourceDef, SourceFormat, SourceRegistry};
use async_trait::async_trait;
use bytes::Bytes;
use parking_lot::Mutex;
use roaring::RoaringTreemap;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use smk_core::{AppError, ErrorCode, Settings, new_id, now_ms};
use smk_geo::{AreaSpec, RowSpans, TileCoord, TileMatrixSet, cover_area_zooms};
use smk_jobs::{Job, JobContext, JobManager, JobOutcome};
use smk_net::{
    DomainGuard, DynamicLimiter, FetchOutcome, HostLimiter, HttpPool, ImgFmt, RateLimitAction,
    RiskSignal, SafeSpeedController, SourceRateLimiter, provider_key, redact_url,
    retry_fetch_observed, sniff,
};
use smk_store::{
    FinalMeta, InitMeta, MbtilesMode, MbtilesWriter, TileKey, TileWrite, WriterMsg, create_mbtiles,
    finalize_mbtiles_metadata, format_xxh3_hex, open_mbtiles_reader, open_mbtiles_writer,
    xxh3_hash128,
};
use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};
use url::Url;

const BITMAP_SAVE_INTERVAL: Duration = Duration::from_secs(2);

/// 下载任务高级选项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", default)]
pub struct DownloadOptions {
    /// 并发覆盖值（`Some(n)` 时按用户指定值生效；`None` 时按全局/图源设置自动调度）
    pub concurrency: Option<u32>,
    /// QPS 覆盖值
    pub qps: Option<u32>,
    /// 原地重试次数（默认 3）
    pub retries: u8,
    /// 失败重跑轮数（默认 3）
    pub failure_rounds: u8,
    /// 是否启用 AIMD 自适应并发（默认 true）
    pub adaptive: bool,
    /// 存储方式（`mbtiles` 单文件或 `directory` 散文件目录 `{z}/{x}/{y}.{ext}`）
    pub storage: TileStorageMode,
    /// 自定义保存目录（`None` 时保存到当前工作区 `tiles/`）
    pub output_dir: Option<String>,
    /// 输出图像格式（`original` 原样 / `png` / `jpeg` / `webp`）
    pub output_format: TileOutputFormat,
    /// JPEG 编码质量（1–100，默认 85）
    pub jpeg_quality: u8,
}

impl Default for DownloadOptions {
    fn default() -> Self {
        Self {
            concurrency: None,
            qps: None,
            retries: 3,
            failure_rounds: 3,
            adaptive: true,
            storage: TileStorageMode::Mbtiles,
            output_dir: None,
            output_format: TileOutputFormat::Original,
            jpeg_quality: 85,
        }
    }
}

/// 瓦片下载任务规格。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct TileTaskSpec {
    /// 版本号（固定为 1）
    pub version: u32,
    /// 任务名称
    pub name: String,
    /// 图源 ID
    pub source_id: String,
    /// 下载区域
    pub area: AreaSpec,
    /// 目标缩放级别（升序去重）
    pub zooms: Vec<u8>,
    /// 下载选项
    pub options: DownloadOptions,
}

/// 瓦片下载作业依赖注入。
#[derive(Clone)]
pub struct TileDeps {
    /// HTTP 连接池
    pub http: HttpPool,
    /// 图源注册表
    pub sources: SourceRegistry,
    /// 凭据存储
    pub creds: CredStore,
    /// 工作区根目录
    pub workspace: PathBuf,
    /// 全局设置监听通道
    pub settings: watch::Receiver<Arc<Settings>>,
    /// 跨任务共享服务商防封护盾
    pub guard: DomainGuard,
}

/// 向 [`JobManager`] 注册 `TaskKind::Tiles` 工厂。
pub fn register_tile_job(mgr: &JobManager, deps: TileDeps) {
    mgr.register(
        smk_core::TaskKind::Tiles,
        Arc::new(move |spec_json: &str| {
            let spec: TileTaskSpec = serde_json::from_str(spec_json).map_err(|e| {
                AppError::new(ErrorCode::InvalidArgument, "瓦片任务规格 JSON 无效")
                    .with_detail(e.to_string())
            })?;
            Ok(Arc::new(TileDownloadJob {
                spec,
                deps: deps.clone(),
            }))
        }),
    );
}

/// 对已完成但含错的任务重启以重跑失败瓦片。
pub async fn retry_failed_task(
    mgr: &JobManager,
    id: &str,
) -> Result<smk_jobs::TaskSummary, AppError> {
    mgr.start(id).await
}

/// 瓦片下载作业实现。
pub struct TileDownloadJob {
    /// 任务规格
    pub spec: TileTaskSpec,
    /// 共享运行依赖
    pub deps: TileDeps,
}

#[derive(Debug, Clone, Copy)]
struct WorkItem {
    z: u8,
    x: u32,
    y: u32,
    idx: u64,
}

enum WorkSource {
    /// 跨多级流式规划（避免一次性分配海量 Vec，且消除级间尾部空转）
    Spans {
        spans_list: Vec<RowSpans>,
        done_by_zoom: HashMap<u8, RoaringTreemap>,
    },
    /// 失败重跑清单
    List(Vec<WorkItem>),
}

#[derive(Clone)]
enum TileSink {
    Mbtiles(MbtilesWriter),
    Directory(DirectoryWriter),
}

impl TileSink {
    fn send_tile(
        &self,
        item: WorkItem,
        ext: &'static str,
        data: Bytes,
        hash: [u8; 16],
    ) -> Result<(), AppError> {
        match self {
            Self::Mbtiles(w) => w
                .send(WriterMsg::Tiles(vec![TileWrite {
                    z: item.z,
                    x: item.x,
                    y: item.y,
                    idx: item.idx,
                    data,
                    hash,
                }]))
                .map_err(AppError::from),
            Self::Directory(w) => w.send(DirWriterMsg::Tiles(vec![DirTileWrite {
                z: item.z,
                x: item.x,
                y: item.y,
                idx: item.idx,
                ext,
                data,
            }])),
        }
    }

    fn send_empty(&self, key: TileKey) {
        match self {
            Self::Mbtiles(w) => {
                let _ = w.send(WriterMsg::Empty(vec![key]));
            }
            Self::Directory(w) => {
                let _ = w.send(DirWriterMsg::Empty(vec![key]));
            }
        }
    }

    fn send_failed(&self, key: TileKey, attempts: u32, reason: String) {
        match self {
            Self::Mbtiles(w) => {
                let _ = w.send(WriterMsg::Failed(vec![(key, attempts, reason)]));
            }
            Self::Directory(w) => {
                let _ = w.send(DirWriterMsg::Failed(vec![(key, attempts, reason)]));
            }
        }
    }

    async fn flush(&self) -> Result<(), AppError> {
        match self {
            Self::Mbtiles(w) => w.flush().await.map_err(AppError::from),
            Self::Directory(w) => w.flush().await,
        }
    }

    async fn close(&self) -> Result<(), AppError> {
        match self {
            Self::Mbtiles(w) => w.close().await.map_err(AppError::from),
            Self::Directory(w) => w.close().await,
        }
    }
}

#[async_trait]
impl Job for TileDownloadJob {
    async fn run(&self, mut ctx: JobContext) -> Result<JobOutcome, AppError> {
        let settings = self.deps.settings.borrow().clone();
        let source = self.deps.sources.get(&self.spec.source_id).ok_or_else(|| {
            AppError::new(
                ErrorCode::NotFound,
                format!("图源 {} 不存在", self.spec.source_id),
            )
        })?;
        let tpl = source.compile_template()?;

        let cred_secret = if tpl.needs_key() {
            let cred_name = source
                .auth
                .as_ref()
                .and_then(|a| a.credential.as_deref())
                .ok_or_else(|| AppError::new(ErrorCode::CredentialMissing, "图源缺少凭据名配置"))?;
            let val = self.deps.creds.get(cred_name).ok_or_else(|| {
                AppError::new(
                    ErrorCode::CredentialMissing,
                    format!("缺少凭据 {cred_name}，请先在设置中配置"),
                )
            })?;
            Some(val)
        } else {
            None
        };

        let mut zooms = self.spec.zooms.clone();
        zooms.sort_unstable();
        zooms.dedup();
        zooms.retain(|&z| {
            if z < source.zoom[0] || z > source.zoom[1] {
                ctx.log.warn(format!(
                    "z{z} 超出图源支持范围 [{}, {}]，已忽略",
                    source.zoom[0], source.zoom[1]
                ));
                false
            } else {
                true
            }
        });
        if zooms.is_empty() {
            return Err(AppError::new(
                ErrorCode::InvalidArgument,
                "没有位于图源支持范围内的缩放级别",
            ));
        }

        let source_cap = source.limits.concurrency.max(1);
        let (target_conc, max_conc, slow_start) = if let Some(req) = self.spec.options.concurrency {
            let c = req.clamp(1, 256);
            (c, c, false)
        } else {
            let target = source_cap;
            let ceiling = if self.spec.options.adaptive && source.limits.qps == 0 {
                (target.saturating_mul(4) / 3).clamp(target, 64)
            } else {
                target
            };
            (target, ceiling, self.spec.options.adaptive)
        };
        let qps = self.spec.options.qps.unwrap_or(source.limits.qps);
        let storage_mode = self.spec.options.storage;
        let output_format = self.spec.options.output_format;
        let jpeg_quality = self.spec.options.jpeg_quality.clamp(1, 100);
        let provider = provider_key(&source.group, &source.id);
        self.deps.guard.reset_provider(&provider);

        let speed_ctrl = Arc::new(Mutex::new(SafeSpeedController::new(
            target_conc,
            max_conc,
            slow_start,
            Instant::now(),
        )));
        let initial_conc = speed_ctrl.lock().limit();

        ctx.progress.set_concurrency(initial_conc);
        ctx.progress.set_phase("planning");
        ctx.log.info(format!(
            "开始规划瓦片任务：图源={}，级别={:?}，存储={:?}，格式={:?}，智能并发={}→{}（安全上限={}）",
            source.name, zooms, storage_mode, output_format, initial_conc, target_conc, max_conc
        ));

        // 1. 准备或复用数据集与输出目标（MBTiles 文件或散文件目录）
        let (dataset_id, output_path) = self.ensure_dataset(&ctx, &source, &zooms).await?;
        ctx.log.info(format!("输出位置：{}", output_path.display()));

        // 2. 计算各级别覆盖 RowSpans
        let area = self.spec.area.clone();
        let tms = TileMatrixSet::get(source.tms);
        let source_datum = source.datum;
        let zooms_cover = zooms.clone();
        let spans_list = tokio::task::spawn_blocking(move || {
            cover_area_zooms(&area, tms, source_datum, &zooms_cover)
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
        .map_err(AppError::from)?;

        let span_by_zoom: HashMap<u8, RowSpans> =
            spans_list.iter().cloned().map(|s| (s.z, s)).collect();

        // 3. 加载或重建每级别位图
        let bitmaps: HashMap<u8, RoaringTreemap> = self
            .load_or_rebuild_bitmaps(&ctx, storage_mode, &output_path, &spans_list, &zooms)
            .await?;

        let total_tiles: u64 = spans_list.iter().map(RowSpans::count).sum();
        let initial_done_from_bm: u64 = bitmaps.values().map(RoaringTreemap::len).sum();

        let (actual_map_count, actual_empty_count, initial_failed) = match storage_mode {
            TileStorageMode::Mbtiles => {
                let p = output_path.clone();
                tokio::task::spawn_blocking(move || {
                    let r = open_mbtiles_reader(&p, MbtilesMode::ReadOnly)?;
                    let mut m = 0u64;
                    for z in r.zooms()? {
                        m += r.count(z)?;
                    }
                    Ok::<_, smk_store::StoreError>((m, r.empty_count()?, r.failed_count()?))
                })
                .await
                .map_err(|e| AppError::internal(e.to_string()))?
                .map_err(AppError::from)?
            }
            TileStorageMode::Directory => {
                let p = output_path.clone();
                let z_list = zooms.clone();
                tokio::task::spawn_blocking(move || {
                    let (disk_tiles, _) = count_directory_tiles_and_bytes(&p, &z_list);
                    let failed = count_directory_failed(&p);
                    (
                        disk_tiles,
                        initial_done_from_bm.saturating_sub(disk_tiles),
                        failed,
                    )
                })
                .await
                .map_err(|e| AppError::internal(e.to_string()))?
            }
        };

        // 进度条保持 done + empty == 位图已完成数量；done_counter 计成功瓦片，empty_counter 计空瓦片
        let init_empty = actual_empty_count.min(initial_done_from_bm);
        let init_done = actual_map_count.max(initial_done_from_bm.saturating_sub(init_empty));
        ctx.progress.set_total(total_tiles);
        ctx.progress.set_done(init_done);
        ctx.progress.set_empty(init_empty);
        ctx.progress.set_failed(initial_failed);

        // 4. 启动写入器（MBTiles 或散文件目录）
        let (sink, mut commit_rx) = match storage_mode {
            TileStorageMode::Mbtiles => {
                let (w, rx) = open_mbtiles_writer(&output_path).map_err(AppError::from)?;
                (TileSink::Mbtiles(w), rx)
            }
            TileStorageMode::Directory => {
                let (w, rx) = open_directory_writer(output_path.clone())?;
                (TileSink::Directory(w), rx)
            }
        };

        let shared_bitmaps = Arc::new(Mutex::new(bitmaps));
        let empty_counter = Arc::new(AtomicU64::new(init_empty));
        let format_counts = Arc::new(Mutex::new(HashMap::<ImgFmt, u64>::new()));
        let tracker_progress = ctx.progress.clone();
        let tracker_bitmaps = Arc::clone(&shared_bitmaps);
        let tracker_empty = Arc::clone(&empty_counter);
        let tracker_catalog = ctx.catalog.clone();
        let tracker_tid = ctx.task_id.clone();
        let totals_map: Arc<HashMap<u8, u64>> =
            Arc::new(spans_list.iter().map(|s| (s.z, s.count())).collect());

        let tracker_handle = tokio::spawn(async move {
            let mut dirty_zooms = HashSet::new();
            let mut tick = tokio::time::interval(BITMAP_SAVE_INTERVAL);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

            loop {
                tokio::select! {
                    msg = commit_rx.recv() => match msg {
                        Some(committed) => {
                            let new_total = committed.done.len() as u64;
                            let new_empty = committed.empty_count;
                            let new_tiles = new_total.saturating_sub(new_empty);
                            if new_tiles > 0 {
                                tracker_progress.add_done(new_tiles);
                            }
                            if new_empty > 0 {
                                tracker_progress.add_empty(new_empty);
                                tracker_empty.fetch_add(new_empty, Ordering::Relaxed);
                            }
                            if committed.bytes > 0 {
                                tracker_progress.add_bytes(committed.bytes);
                            }

                            let mut guard = tracker_bitmaps.lock();
                            for (z, idx) in committed.done {
                                guard.entry(z).or_default().insert(idx);
                                dirty_zooms.insert(z);
                            }
                        }
                        None => break,
                    },
                    _ = tick.tick() => {
                        if !dirty_zooms.is_empty() {
                            let snapshot = snapshot_dirty(&tracker_bitmaps, &mut dirty_zooms, &totals_map);
                            persist_bitmaps(&tracker_catalog, &tracker_tid, snapshot).await;
                        }
                    }
                }
            }

            // 最后一次刷新剩余脏位图
            dirty_zooms.extend(totals_map.keys().copied());
            let snapshot = snapshot_dirty(&tracker_bitmaps, &mut dirty_zooms, &totals_map);
            persist_bitmaps(&tracker_catalog, &tracker_tid, snapshot).await;
        });

        let limiter = DynamicLimiter::new(initial_conc);
        let sub_count = u32::try_from(source.subdomains.len().max(1)).unwrap_or(1);
        let per_host_base = settings
            .download
            .per_host_concurrency
            .max(target_conc.div_ceil(sub_count))
            .min(max_conc);
        let host_limiter = Arc::new(HostLimiter::new(per_host_base, max_conc));
        let rate_limiter = Arc::new(SourceRateLimiter::new(qps));
        let warned_fmt_mismatch = Arc::new(AtomicBool::new(false));
        let empty_hashes: Arc<HashSet<String>> =
            Arc::new(source.empty.hashes.iter().cloned().collect());

        let req_timeout = Duration::from_millis(u64::from(settings.net.request_timeout_ms));

        let mut outcome: Option<JobOutcome> = None;

        // 5. 跨级别无缝流水线下载（消除逐级长尾空转）
        ctx.progress.set_phase("downloading");
        let done_snapshot = shared_bitmaps.lock().clone();
        let has_remaining = spans_list.iter().any(|sp| {
            let done_len = done_snapshot.get(&sp.z).map_or(0, RoaringTreemap::len);
            done_len < sp.count()
        });

        if has_remaining {
            if ctx.cancel.is_cancelled() {
                outcome = Some(JobOutcome::Canceled);
            } else if *ctx.pause.borrow() {
                outcome = Some(JobOutcome::Paused { reason: None });
            } else {
                outcome = run_pipeline(
                    WorkSource::Spans {
                        spans_list: spans_list.clone(),
                        done_by_zoom: done_snapshot,
                    },
                    &source,
                    &tpl,
                    cred_secret.as_deref(),
                    &self.deps.http,
                    &limiter,
                    max_conc,
                    &host_limiter,
                    &rate_limiter,
                    &speed_ctrl,
                    &self.deps.guard,
                    &provider,
                    &empty_hashes,
                    &warned_fmt_mismatch,
                    &format_counts,
                    &sink,
                    output_format,
                    jpeg_quality,
                    self.spec.options.retries,
                    self.spec.options.adaptive,
                    req_timeout,
                    &ctx,
                )
                .await;
            }
        }

        // 6. 失败重跑轮次
        if outcome.is_none() {
            let rounds = self.spec.options.failure_rounds;
            for round in 1..=rounds {
                if ctx.cancel.is_cancelled() {
                    outcome = Some(JobOutcome::Canceled);
                    break;
                }
                if *ctx.pause.borrow() {
                    outcome = Some(JobOutcome::Paused { reason: None });
                    break;
                }

                // 等待之前提交的写批落盘
                let _ = sink.flush().await;

                let failed_coords = match &sink {
                    TileSink::Mbtiles(_) => {
                        let p = output_path.clone();
                        tokio::task::spawn_blocking(move || {
                            open_mbtiles_reader(&p, MbtilesMode::ReadOnly)?.failed_all()
                        })
                        .await
                        .map_err(|e| AppError::internal(e.to_string()))?
                        .map_err(AppError::from)?
                    }
                    TileSink::Directory(w) => w.failed_coords(),
                };

                if failed_coords.is_empty() {
                    break;
                }

                ctx.progress.set_phase("retrying");
                ctx.log.info(format!(
                    "第 {round}/{rounds} 轮失败重试：共 {} 个瓦片",
                    failed_coords.len()
                ));

                let wait = Duration::from_secs(10 * u64::from(round));
                tokio::select! {
                    biased;
                    () = ctx.cancel.cancelled() => {
                        outcome = Some(JobOutcome::Canceled);
                        break;
                    }
                    _ = ctx.pause.changed() => {
                        if *ctx.pause.borrow() {
                            outcome = Some(JobOutcome::Paused { reason: None });
                            break;
                        }
                    }
                    () = tokio::time::sleep(wait) => {}
                }

                let retry_items: Vec<WorkItem> = failed_coords
                    .into_iter()
                    .filter_map(|(z, x, y)| {
                        span_by_zoom
                            .get(&z)
                            .and_then(|sp| sp.index_of(x, y))
                            .map(|idx| WorkItem { z, x, y, idx })
                    })
                    .collect();

                if retry_items.is_empty() {
                    break;
                }

                let stage_res = run_pipeline(
                    WorkSource::List(retry_items),
                    &source,
                    &tpl,
                    cred_secret.as_deref(),
                    &self.deps.http,
                    &limiter,
                    max_conc,
                    &host_limiter,
                    &rate_limiter,
                    &speed_ctrl,
                    &self.deps.guard,
                    &provider,
                    &empty_hashes,
                    &warned_fmt_mismatch,
                    &format_counts,
                    &sink,
                    output_format,
                    jpeg_quality,
                    self.spec.options.retries,
                    self.spec.options.adaptive,
                    req_timeout,
                    &ctx,
                )
                .await;

                if let Some(res_out) = stage_res {
                    outcome = Some(res_out);
                    break;
                }
            }
        }

        // 7. 收尾：刷盘、关闭 writer 并等待位图持久化
        ctx.progress.set_phase("finalizing");
        let _ = sink.flush().await;
        let _ = sink.close().await;
        let _ = tracker_handle.await;

        // 再次同步准确的 failed 计数
        let final_failed = match storage_mode {
            TileStorageMode::Mbtiles => {
                let p = output_path.clone();
                tokio::task::spawn_blocking(move || {
                    open_mbtiles_reader(&p, MbtilesMode::ReadOnly)?.failed_count()
                })
                .await
                .map_err(|e| AppError::internal(e.to_string()))?
                .map_err(AppError::from)?
            }
            TileStorageMode::Directory => {
                let p = output_path.clone();
                tokio::task::spawn_blocking(move || count_directory_failed(&p))
                    .await
                    .map_err(|e| AppError::internal(e.to_string()))?
            }
        };
        ctx.progress.set_failed(final_failed);

        if let Some(early) = outcome {
            return Ok(early);
        }

        // 写入最终元数据并更新 datasets 记录
        let bounds = smk_geo::area::validate(&self.spec.area)
            .ok()
            .map(|r| r.bbox_wgs84);
        let min_zoom = zooms.first().copied();
        let max_zoom = zooms.last().copied();
        let center = bounds
            .zip(min_zoom)
            .map(|([w, s, e, n], z)| (f64::midpoint(w, e), f64::midpoint(s, n), z));

        let (dominant_fmt, is_mixed) =
            resolve_final_format(&format_counts, source.format, output_format);
        let format_label = if is_mixed {
            "mixed".to_owned()
        } else {
            dominant_fmt.clone()
        };

        let file_bytes = match storage_mode {
            TileStorageMode::Mbtiles => {
                let final_meta = FinalMeta {
                    bounds,
                    center,
                    min_zoom,
                    max_zoom,
                    format: dominant_fmt,
                    mixed: is_mixed,
                };
                let p_meta = output_path.clone();
                tokio::task::spawn_blocking(move || {
                    finalize_mbtiles_metadata(&p_meta, &final_meta)
                })
                .await
                .map_err(|e| AppError::internal(e.to_string()))?
                .map_err(AppError::from)?;
                std::fs::metadata(&output_path).map_or(0, |m| m.len())
            }
            TileStorageMode::Directory => {
                let dir_meta = DirectoryMetadata {
                    name: self.spec.name.clone(),
                    source_id: source.id.clone(),
                    datum: source.datum.to_string(),
                    format: format_label.clone(),
                    layout: "{z}/{x}/{y}.{ext}".to_owned(),
                    attribution: source.attribution.clone(),
                    bounds,
                    min_zoom,
                    max_zoom,
                    created_at: now_ms(),
                };
                let p_meta = output_path.clone();
                let z_list = zooms.clone();
                tokio::task::spawn_blocking(move || {
                    write_directory_metadata(&p_meta, &dir_meta)?;
                    let (_, bytes) = count_directory_tiles_and_bytes(&p_meta, &z_list);
                    Ok::<_, AppError>(bytes)
                })
                .await
                .map_err(|e| AppError::internal(e.to_string()))??
            }
        };

        let ds_info = DatasetInfo {
            id: dataset_id,
            kind: DatasetKind::Tiles,
            title: self.spec.name.clone(),
            path: output_path.to_string_lossy().into_owned(),
            exists: true,
            bytes: file_bytes,
            min_zoom,
            max_zoom,
            bounds,
            format: Some(format_label),
            source_id: Some(source.id.clone()),
            datum: Some(source.datum),
            tile_layout: match self.spec.options.storage {
                TileStorageMode::Directory => Some(crate::tile_layout::TileDirLayout::Zxy),
                TileStorageMode::Mbtiles => None,
            },
            attribution: if source.attribution.is_empty() {
                None
            } else {
                Some(source.attribution.clone())
            },
            created_at: now_ms(),
        };
        update_dataset(&ctx.catalog, &ds_info).await?;

        if final_failed > 0 {
            Ok(JobOutcome::CompletedWithErrors)
        } else {
            Ok(JobOutcome::Completed)
        }
    }
}

impl TileDownloadJob {
    async fn ensure_dataset(
        &self,
        ctx: &JobContext,
        source: &SourceDef,
        zooms: &[u8],
    ) -> Result<(String, PathBuf), AppError> {
        let tid = ctx.task_id.clone();
        let existing_ds: Option<(String, String)> = ctx
            .catalog
            .read(move |conn| {
                let ds_id: Option<String> = conn
                    .query_row(
                        "SELECT dataset_id FROM tasks WHERE id=?1",
                        params![tid],
                        |r| r.get(0),
                    )
                    .optional()?
                    .flatten();
                if let Some(id) = ds_id {
                    let path: Option<String> = conn
                        .query_row("SELECT path FROM datasets WHERE id=?1", params![id], |r| {
                            r.get(0)
                        })
                        .optional()?;
                    if let Some(p) = path {
                        return Ok(Some((id, p)));
                    }
                }
                Ok(None)
            })
            .await
            .map_err(AppError::from)?;

        if let Some((ds_id, path)) = existing_ds {
            let pb = PathBuf::from(&path);
            if pb.exists() {
                return Ok((ds_id, pb));
            }
        }

        let ds_id = new_id();
        let base_dir = self
            .spec
            .options
            .output_dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map_or_else(|| self.deps.workspace.join("tiles"), PathBuf::from);

        let base_dir_c = base_dir.clone();
        tokio::task::spawn_blocking(move || std::fs::create_dir_all(&base_dir_c))
            .await
            .map_err(|e| AppError::internal(e.to_string()))?
            .map_err(|e| {
                AppError::new(ErrorCode::Io, "无法创建所选保存目录").with_detail(e.to_string())
            })?;

        let stem = sanitize_output_name(&self.spec.name, &ds_id);
        let created_at = now_ms();
        let initial_fmt = resolve_initial_format(self.spec.options.output_format, source.format);
        let bounds = smk_geo::area::validate(&self.spec.area)
            .ok()
            .map(|r| r.bbox_wgs84);

        let reserved_lower: HashSet<String> = ctx
            .catalog
            .read(|conn| {
                let mut stmt = conn.prepare("SELECT path FROM datasets")?;
                let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
                let mut set = HashSet::new();
                for row in rows {
                    set.insert(row?.to_ascii_lowercase());
                }
                Ok(set)
            })
            .await
            .unwrap_or_default();

        let output_path = match self.spec.options.storage {
            TileStorageMode::Mbtiles => {
                let mbtiles_path = pick_unique_output_path_excluding(
                    &base_dir,
                    &stem,
                    Some("mbtiles"),
                    &reserved_lower,
                );
                // 从 spec 复制并脱敏（不包含任何凭据明文）
                let area_json =
                    serde_json::to_string(&self.spec.area).map_err(AppError::internal)?;
                let spec_json = serde_json::to_string(&self.spec).map_err(AppError::internal)?;
                let init = InitMeta {
                    name: self.spec.name.clone(),
                    format: initial_fmt.clone(),
                    attribution: source.attribution.clone(),
                    source_id: source.id.clone(),
                    datum: source.datum.to_string(),
                    area_json,
                    spec_json,
                    created_at,
                };
                let p_create = mbtiles_path.clone();
                tokio::task::spawn_blocking(move || create_mbtiles(&p_create, &init))
                    .await
                    .map_err(|e| AppError::internal(e.to_string()))?
                    .map_err(AppError::from)?;
                mbtiles_path
            }
            TileStorageMode::Directory => {
                let out_dir =
                    pick_unique_output_path_excluding(&base_dir, &stem, None, &reserved_lower);
                let dir_meta = DirectoryMetadata {
                    name: self.spec.name.clone(),
                    source_id: source.id.clone(),
                    datum: source.datum.to_string(),
                    format: initial_fmt.clone(),
                    layout: "{z}/{x}/{y}.{ext}".to_owned(),
                    attribution: source.attribution.clone(),
                    bounds,
                    min_zoom: zooms.first().copied(),
                    max_zoom: zooms.last().copied(),
                    created_at,
                };
                let p_create = out_dir.clone();
                tokio::task::spawn_blocking(move || write_directory_metadata(&p_create, &dir_meta))
                    .await
                    .map_err(|e| AppError::internal(e.to_string()))??;
                out_dir
            }
        };

        let ds_info = DatasetInfo {
            id: ds_id.clone(),
            kind: DatasetKind::Tiles,
            title: self.spec.name.clone(),
            path: output_path.to_string_lossy().into_owned(),
            exists: true,
            bytes: 0,
            min_zoom: zooms.first().copied(),
            max_zoom: zooms.last().copied(),
            bounds,
            format: Some(initial_fmt),
            source_id: Some(source.id.clone()),
            datum: Some(source.datum),
            tile_layout: match self.spec.options.storage {
                TileStorageMode::Directory => Some(crate::tile_layout::TileDirLayout::Zxy),
                TileStorageMode::Mbtiles => None,
            },
            attribution: if source.attribution.is_empty() {
                None
            } else {
                Some(source.attribution.clone())
            },
            created_at,
        };
        insert_dataset(&ctx.catalog, &ds_info).await?;

        let tid_up = ctx.task_id.clone();
        let ds_up = ds_id.clone();
        ctx.catalog
            .write(move |tx| {
                tx.execute(
                    "UPDATE tasks SET dataset_id=?1 WHERE id=?2",
                    params![ds_up, tid_up],
                )?;
                Ok(())
            })
            .await
            .map_err(AppError::from)?;

        Ok((ds_id, output_path))
    }

    async fn load_or_rebuild_bitmaps(
        &self,
        ctx: &JobContext,
        storage: TileStorageMode,
        output_path: &Path,
        spans_list: &[RowSpans],
        zooms: &[u8],
    ) -> Result<HashMap<u8, RoaringTreemap>, AppError> {
        let tid = ctx.task_id.clone();
        let stored: HashMap<u8, (u64, Vec<u8>)> = ctx
            .catalog
            .read(move |conn| {
                let mut stmt =
                    conn.prepare("SELECT z, total, bitmap FROM task_progress WHERE task_id=?1")?;
                let rows = stmt.query_map(params![tid], |r| {
                    Ok((
                        r.get::<_, u8>(0)?,
                        u64::try_from(r.get::<_, i64>(1)?).unwrap_or(0),
                        r.get::<_, Vec<u8>>(2)?,
                    ))
                })?;
                let mut map = HashMap::new();
                for item in rows {
                    let (z, tot, blob) = item?;
                    map.insert(z, (tot, blob));
                }
                Ok(map)
            })
            .await
            .map_err(AppError::from)?;

        let mut out = HashMap::with_capacity(spans_list.len());
        let mut need_rebuild: Vec<RowSpans> = Vec::new();
        let mut loaded_count = 0u64;

        for spans in spans_list {
            let z = spans.z;
            if let Some((tot, blob)) = stored.get(&z)
                && *tot == spans.count()
                && let Ok(bm) = RoaringTreemap::deserialize_from(Cursor::new(blob))
            {
                loaded_count += bm.len();
                out.insert(z, bm);
                continue;
            }
            if stored.contains_key(&z) {
                ctx.log
                    .warn(format!("z{z} 进度位图与覆盖数量不一致，正在从磁盘数据重建"));
            }
            need_rebuild.push(spans.clone());
        }

        match storage {
            TileStorageMode::Mbtiles => {
                // 读取 MBTiles 实际已提交行数（以 ReadWrite 打开确保崩溃后的 WAL 能被恢复）
                let p_check = output_path.to_path_buf();
                let mbtiles_committed: u64 = tokio::task::spawn_blocking(move || {
                    let reader = open_mbtiles_reader(&p_check, MbtilesMode::ReadWrite)?;
                    let mut total = reader.empty_count()?;
                    for z in reader.zooms()? {
                        total += reader.count(z)?;
                    }
                    Ok::<_, smk_store::StoreError>(total)
                })
                .await
                .map_err(|e| AppError::internal(e.to_string()))?
                .map_err(AppError::from)?;

                // 若未发生异常崩溃前 5s 快照，则缓存位图总数应等于 MBTiles 已提交数；否则全量重建
                if need_rebuild.is_empty() && loaded_count != mbtiles_committed {
                    ctx.log.warn(format!(
                        "任务位图({loaded_count})与 MBTiles 已提交计数({mbtiles_committed})不一致，正在重建位图"
                    ));
                    out.clear();
                    need_rebuild.extend(spans_list.iter().cloned());
                }

                if !need_rebuild.is_empty() {
                    let p = output_path.to_path_buf();
                    let rebuilt = tokio::task::spawn_blocking(move || {
                        let reader = open_mbtiles_reader(&p, MbtilesMode::ReadWrite)?;
                        let mut res = Vec::with_capacity(need_rebuild.len());
                        for sp in &need_rebuild {
                            let bm = reader.rebuild_done(sp.z, sp)?;
                            res.push((sp.z, sp.count(), bm));
                        }
                        Ok::<_, smk_store::StoreError>(res)
                    })
                    .await
                    .map_err(|e| AppError::internal(e.to_string()))?
                    .map_err(AppError::from)?;

                    let mut to_save = Vec::new();
                    for (z, tot, bm) in rebuilt {
                        to_save.push((z, tot, bm.clone()));
                        out.insert(z, bm);
                    }
                    persist_bitmaps(&ctx.catalog, &ctx.task_id, to_save).await;
                }
            }
            TileStorageMode::Directory => {
                let p_check = output_path.to_path_buf();
                let z_list = zooms.to_vec();
                let (disk_tiles, _) = tokio::task::spawn_blocking(move || {
                    count_directory_tiles_and_bytes(&p_check, &z_list)
                })
                .await
                .map_err(|e| AppError::internal(e.to_string()))?;

                if need_rebuild.is_empty() && disk_tiles > loaded_count {
                    ctx.log.warn(format!(
                        "目录已存在瓦片({disk_tiles})多于位图记录({loaded_count})，正在从目录重建位图"
                    ));
                    out.clear();
                    need_rebuild.extend(spans_list.iter().cloned());
                }

                if !need_rebuild.is_empty() {
                    let p = output_path.to_path_buf();
                    let rebuilt = tokio::task::spawn_blocking(move || {
                        let mut res = Vec::with_capacity(need_rebuild.len());
                        for sp in &need_rebuild {
                            let bm = rebuild_directory_done(&p, sp);
                            res.push((sp.z, sp.count(), bm));
                        }
                        res
                    })
                    .await
                    .map_err(|e| AppError::internal(e.to_string()))?;

                    let mut to_save = Vec::new();
                    for (z, tot, bm) in rebuilt {
                        to_save.push((z, tot, bm.clone()));
                        out.insert(z, bm);
                    }
                    persist_bitmaps(&ctx.catalog, &ctx.task_id, to_save).await;
                }
            }
        }

        Ok(out)
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_pipeline(
    work_source: WorkSource,
    source: &SourceDef,
    tpl: &crate::sources::UrlTemplate,
    cred_secret: Option<&str>,
    http: &HttpPool,
    limiter: &Arc<DynamicLimiter>,
    max_workers: u32,
    host_limiter: &Arc<HostLimiter>,
    rate_limiter: &Arc<SourceRateLimiter>,
    speed_ctrl: &Arc<Mutex<SafeSpeedController>>,
    guard: &DomainGuard,
    provider: &str,
    empty_hashes: &Arc<HashSet<String>>,
    warned_fmt_mismatch: &Arc<AtomicBool>,
    format_counts: &Arc<Mutex<HashMap<ImgFmt, u64>>>,
    sink: &TileSink,
    output_format: TileOutputFormat,
    jpeg_quality: u8,
    retries: u8,
    adaptive: bool,
    req_timeout: Duration,
    ctx: &JobContext,
) -> Option<JobOutcome> {
    let workers = max_workers.max(1) as usize;
    let chan_cap = (workers * 4).max(32);
    let (work_tx, work_rx) = mpsc::channel::<WorkItem>(chan_cap);
    let work_rx = Arc::new(tokio::sync::Mutex::new(work_rx));

    let worker_cancel = ctx.cancel.child_token();
    let headers = Arc::new(source.header_map());
    let subdomains = Arc::new(source.subdomains.clone());
    let tpl = Arc::new(tpl.clone());
    let cred_owned = cred_secret.map(ToOwned::to_owned);
    let min_bytes = source.empty.min_bytes as usize;
    let decl_format = source.format;

    // Planner：按级别升序流式投喂，不设级间阻塞栅栏
    let planner_cancel = worker_cancel.clone();
    let mut planner_pause = ctx.pause.clone();
    let planner_prog = ctx.progress.clone();
    let planner_handle = tokio::spawn(async move {
        let mut send_item = async |item: WorkItem| -> bool {
            if planner_cancel.is_cancelled() || *planner_pause.borrow() {
                return false;
            }
            tokio::select! {
                biased;
                () = planner_cancel.cancelled() => false,
                _ = planner_pause.changed() => !*planner_pause.borrow(),
                res = work_tx.send(item) => res.is_ok(),
            }
        };

        match work_source {
            WorkSource::Spans {
                spans_list,
                done_by_zoom,
            } => {
                for spans in spans_list {
                    let existing_bm = done_by_zoom.get(&spans.z);
                    if existing_bm.is_some_and(|bm| bm.len() >= spans.count()) {
                        continue;
                    }
                    planner_prog.set_current_zoom(Some(spans.z));
                    for (i, (x, y)) in spans.iter().enumerate() {
                        let idx = i as u64;
                        if existing_bm.is_some_and(|bm| bm.contains(idx)) {
                            continue;
                        }
                        if !send_item(WorkItem {
                            z: spans.z,
                            x,
                            y,
                            idx,
                        })
                        .await
                        {
                            return;
                        }
                    }
                }
            }
            WorkSource::List(items) => {
                let mut last_z: Option<u8> = None;
                for item in items {
                    if last_z != Some(item.z) {
                        planner_prog.set_current_zoom(Some(item.z));
                        last_z = Some(item.z);
                    }
                    if !send_item(item).await {
                        return;
                    }
                }
            }
        }
    });

    // Workers（按 max_workers 创建，受 DynamicLimiter 实时门控，使 AIMD 升降都能立即生效）
    let mut worker_handles = Vec::with_capacity(workers);
    for _ in 0..workers {
        let rx_c = Arc::clone(&work_rx);
        let http_c = http.clone();
        let lim_c = Arc::clone(limiter);
        let host_c = Arc::clone(host_limiter);
        let rate_c = Arc::clone(rate_limiter);
        let speed_c = Arc::clone(speed_ctrl);
        let guard_c = guard.clone();
        let provider_c = provider.to_owned();
        let empty_h_c = Arc::clone(empty_hashes);
        let warn_fmt_c = Arc::clone(warned_fmt_mismatch);
        let fmt_cnt_c = Arc::clone(format_counts);
        let sink_c = sink.clone();
        let headers_c = Arc::clone(&headers);
        let subs_c = Arc::clone(&subdomains);
        let tpl_c = Arc::clone(&tpl);
        let cred_c = cred_owned.clone();
        let w_cancel = worker_cancel.clone();
        let log_c = ctx.log.clone();
        let prog_c = ctx.progress.clone();

        worker_handles.push(tokio::spawn(async move {
            let mut url_buf = String::with_capacity(192);
            loop {
                if w_cancel.is_cancelled() {
                    break;
                }
                if guard_c.is_tripped(&provider_c).is_some() {
                    w_cancel.cancel();
                    break;
                }
                guard_c.wait_cooldown(&provider_c, &w_cancel).await;
                if w_cancel.is_cancelled() {
                    break;
                }
                let _dyn_permit = tokio::select! {
                    biased;
                    () = w_cancel.cancelled() => break,
                    p = lim_c.acquire() => p,
                };

                let item_opt = {
                    let mut guard = rx_c.lock().await;
                    guard.recv().await
                };
                let Some(item) = item_opt else {
                    break;
                };

                let key = TileKey {
                    z: item.z,
                    x: item.x,
                    y: item.y,
                    idx: item.idx,
                };

                if tpl_c
                    .render(
                        TileCoord {
                            z: item.z,
                            x: item.x,
                            y: item.y,
                        },
                        &subs_c,
                        cred_c.as_deref(),
                        &mut url_buf,
                    )
                    .is_err()
                {
                    sink_c.send_failed(key, 1, "URL 模板渲染失败".to_owned());
                    prog_c.add_failed(1);
                    continue;
                }

                let host = Url::parse(&url_buf)
                    .ok()
                    .and_then(|u| u.host_str().map(ToOwned::to_owned))
                    .unwrap_or_default();

                let _host_permit = tokio::select! {
                    biased;
                    () = w_cancel.cancelled() => break,
                    p = host_c.acquire(&host) => p,
                };

                tokio::select! {
                    biased;
                    () = w_cancel.cancelled() => break,
                    () = rate_c.until_ready() => {}
                }
                guard_c.wait_cooldown(&provider_c, &w_cancel).await;
                if w_cancel.is_cancelled() {
                    break;
                }

                let outcome = retry_fetch_observed(
                    &http_c,
                    &url_buf,
                    &headers_c,
                    retries,
                    &w_cancel,
                    |ra| {
                        let now = Instant::now();
                        if adaptive && let Some(next) = speed_c.lock().on_rate_limit(now) {
                            lim_c.set_limit(next);
                            prog_c.set_concurrency(next);
                        }
                        match guard_c.on_rate_limit(&provider_c, ra, now) {
                            Some(RateLimitAction::Cooldown(dur)) => {
                                log_c.warn(format!(
                                    "上游触发 HTTP 429 限流，已立即减半并发并全局冷却 {}s",
                                    dur.as_secs()
                                ));
                            }
                            Some(RateLimitAction::Tripped(reason)) => {
                                log_c.error(reason);
                                w_cancel.cancel();
                            }
                            None => {}
                        }
                    },
                )
                .await;
                if w_cancel.is_cancelled() {
                    break;
                }

                match outcome {
                    FetchOutcome::Ok {
                        bytes,
                        http2,
                        millis,
                        ..
                    } => {
                        if http2 {
                            host_c.notify_http2(&host);
                        }
                        if let Some(actual_fmt) = sniff(&bytes) {
                            if !format_matches(decl_format, actual_fmt)
                                && !warn_fmt_c.swap(true, Ordering::AcqRel)
                            {
                                log_c.warn(format!(
                                    "图源声明格式为 {decl_format:?}，但实测瓦片为 {actual_fmt:?}，已按实测接受"
                                ));
                            }
                            let orig_hash = xxh3_hash128(&bytes);
                            let hex_hash = format_xxh3_hex(&orig_hash);
                            if bytes.len() < min_bytes || empty_h_c.contains(&hex_hash) {
                                sink_c.send_empty(key);
                            } else {
                                let need_transcode = match output_format {
                                    TileOutputFormat::Original => false,
                                    TileOutputFormat::Png => actual_fmt != ImgFmt::Png,
                                    TileOutputFormat::Jpeg => actual_fmt != ImgFmt::Jpeg,
                                    TileOutputFormat::Webp => actual_fmt != ImgFmt::Webp,
                                };

                                let final_res = if need_transcode {
                                    match tokio::task::spawn_blocking(move || {
                                        transcode_tile_bytes(
                                            bytes,
                                            actual_fmt,
                                            output_format,
                                            jpeg_quality,
                                        )
                                    })
                                    .await
                                    {
                                        Ok(Ok((out_bytes, out_fmt))) => {
                                            let h = xxh3_hash128(&out_bytes);
                                            Ok((out_bytes, out_fmt, h))
                                        }
                                        Ok(Err(e)) => Err(e.message),
                                        Err(e) => Err(format!("图像转码任务异常: {e}")),
                                    }
                                } else {
                                    Ok((bytes, actual_fmt, orig_hash))
                                };

                                match final_res {
                                    Ok((out_bytes, out_fmt, out_hash)) => {
                                        {
                                            let mut fc = fmt_cnt_c.lock();
                                            *fc.entry(out_fmt).or_insert(0) += 1;
                                        }
                                        let _ = sink_c.send_tile(
                                            item,
                                            out_fmt.ext(),
                                            out_bytes,
                                            out_hash,
                                        );
                                    }
                                    Err(reason) => {
                                        sink_c.send_failed(key, 1, reason);
                                        prog_c.add_failed(1);
                                        apply_speed_error(&speed_c, &lim_c, &prog_c, adaptive, false);
                                        guard_c.record_outcome(&provider_c, RiskSignal::Ok);
                                        continue;
                                    }
                                }
                            }
                            apply_speed_ok(&speed_c, &lim_c, &prog_c, adaptive, millis);
                            guard_c.record_outcome(&provider_c, RiskSignal::Ok);
                        } else {
                            // 返回非图片内容（例如 HTML 验证码/风控拦截页），纳入强风控熔断
                            log_c.warn(format!(
                                "瓦片 {}/{}/{} 返回非图像内容，疑似风控/验证码页 ({})",
                                item.z,
                                item.x,
                                item.y,
                                redact_url(&url_buf)
                            ));
                            sink_c.send_failed(
                                key,
                                u32::from(retries) + 1,
                                "响应内容不是有效图像（疑似风控拦截页）".to_owned(),
                            );
                            prog_c.add_failed(1);
                            apply_speed_error(&speed_c, &lim_c, &prog_c, adaptive, true);
                            if let Some(reason) = guard_c.record_outcome(
                                &provider_c,
                                RiskSignal::Challenge("上游返回非图像内容/疑似验证码页".to_owned()),
                            ) {
                                log_c.error(reason);
                                w_cancel.cancel();
                                break;
                            }
                        }
                    }
                    FetchOutcome::Empty { .. } => {
                        sink_c.send_empty(key);
                        apply_speed_ok(&speed_c, &lim_c, &prog_c, adaptive, 0);
                        guard_c.record_outcome(&provider_c, RiskSignal::Ok);
                    }
                    FetchOutcome::Retryable { reason, .. } => {
                        sink_c.send_failed(key, u32::from(retries) + 1, reason.clone());
                        prog_c.add_failed(1);
                        let is_timeout = reason.contains("timed out") || reason.contains("超时");
                        apply_speed_error(&speed_c, &lim_c, &prog_c, adaptive, is_timeout);
                        guard_c.record_outcome(&provider_c, RiskSignal::Ok);
                    }
                    FetchOutcome::TileFailed { reason } => {
                        sink_c.send_failed(key, 1, reason);
                        prog_c.add_failed(1);
                        apply_speed_error(&speed_c, &lim_c, &prog_c, adaptive, false);
                        guard_c.record_outcome(&provider_c, RiskSignal::Ok);
                    }
                    FetchOutcome::Blocked { reason } => {
                        sink_c.send_failed(key, 1, reason.clone());
                        prog_c.add_failed(1);
                        apply_speed_error(&speed_c, &lim_c, &prog_c, adaptive, true);
                        if let Some(trip_reason) =
                            guard_c.record_outcome(&provider_c, RiskSignal::Challenge(reason))
                        {
                            log_c.error(trip_reason);
                            w_cancel.cancel();
                            break;
                        }
                    }
                    FetchOutcome::Denied { status } => {
                        sink_c.send_failed(key, 1, format!("HTTP {status}"));
                        prog_c.add_failed(1);
                        apply_speed_error(&speed_c, &lim_c, &prog_c, adaptive, false);
                        if let Some(trip_reason) =
                            guard_c.record_outcome(&provider_c, RiskSignal::Denied(status))
                        {
                            log_c.error(trip_reason);
                            w_cancel.cancel();
                            break;
                        }
                    }
                }
            }
        }));
    }

    let planner_abort = planner_handle.abort_handle();

    // 等待全部完成，或响应 cancel / pause / auth_fatal
    let mut pause_rx = ctx.pause.clone();
    let workers_join = async {
        let _ = planner_handle.await;
        for h in worker_handles {
            let _ = h.await;
        }
    };
    tokio::pin!(workers_join);

    loop {
        tokio::select! {
            biased;
            () = ctx.cancel.cancelled() => {
                worker_cancel.cancel();
                return Some(JobOutcome::Canceled);
            }
            () = &mut workers_join => {
                if let Some(reason) = guard.is_tripped(provider) {
                    return Some(JobOutcome::Paused {
                        reason: Some(reason),
                    });
                }
                if *pause_rx.borrow() {
                    return Some(JobOutcome::Paused { reason: None });
                }
                return None;
            }
            _ = pause_rx.changed() => {
                if *pause_rx.borrow() {
                    planner_abort.abort();
                    let _ = tokio::time::timeout(req_timeout, &mut workers_join).await;
                    worker_cancel.cancel();
                    return Some(JobOutcome::Paused { reason: None });
                }
            }
        }
    }
}

fn apply_speed_ok(
    ctrl: &Arc<Mutex<SafeSpeedController>>,
    limiter: &Arc<DynamicLimiter>,
    prog: &smk_jobs::ProgressReporter,
    adaptive: bool,
    millis: u32,
) {
    if !adaptive {
        return;
    }
    if let Some(next) = ctrl.lock().on_ok(millis, Instant::now()) {
        limiter.set_limit(next);
        prog.set_concurrency(next);
    }
}

fn apply_speed_error(
    ctrl: &Arc<Mutex<SafeSpeedController>>,
    limiter: &Arc<DynamicLimiter>,
    prog: &smk_jobs::ProgressReporter,
    adaptive: bool,
    is_timeout: bool,
) {
    if !adaptive {
        return;
    }
    if let Some(next) = ctrl.lock().on_error(is_timeout, Instant::now()) {
        limiter.set_limit(next);
        prog.set_concurrency(next);
    }
}

const fn format_matches(decl: SourceFormat, actual: ImgFmt) -> bool {
    match decl {
        SourceFormat::Auto => true,
        SourceFormat::Png => matches!(actual, ImgFmt::Png),
        SourceFormat::Jpeg => matches!(actual, ImgFmt::Jpeg),
        SourceFormat::Webp => matches!(actual, ImgFmt::Webp),
    }
}

fn resolve_initial_format(output: TileOutputFormat, decl: SourceFormat) -> String {
    match output {
        TileOutputFormat::Png => "png".to_owned(),
        TileOutputFormat::Jpeg => "jpg".to_owned(),
        TileOutputFormat::Webp => "webp".to_owned(),
        TileOutputFormat::Original => match decl {
            SourceFormat::Png | SourceFormat::Auto => "png".to_owned(),
            SourceFormat::Jpeg => "jpg".to_owned(),
            SourceFormat::Webp => "webp".to_owned(),
        },
    }
}

fn resolve_final_format(
    counts: &Arc<Mutex<HashMap<ImgFmt, u64>>>,
    decl: SourceFormat,
    output: TileOutputFormat,
) -> (String, bool) {
    let map = counts.lock();
    if map.is_empty() {
        return (resolve_initial_format(output, decl), false);
    }
    let mixed = map.len() > 1;
    let dominant = map
        .iter()
        .max_by_key(|(_, cnt)| *cnt)
        .map_or("png", |(fmt, _)| fmt.ext());
    (dominant.to_owned(), mixed)
}

fn snapshot_dirty(
    bitmaps: &Arc<Mutex<HashMap<u8, RoaringTreemap>>>,
    dirty: &mut HashSet<u8>,
    totals: &HashMap<u8, u64>,
) -> Vec<(u8, u64, RoaringTreemap)> {
    let guard = bitmaps.lock();
    let mut out = Vec::with_capacity(dirty.len());
    for z in dirty.drain() {
        if let (Some(bm), Some(&tot)) = (guard.get(&z), totals.get(&z)) {
            out.push((z, tot, bm.clone()));
        }
    }
    out
}

async fn persist_bitmaps(
    catalog: &smk_store::Catalog,
    task_id: &str,
    items: Vec<(u8, u64, RoaringTreemap)>,
) {
    if items.is_empty() {
        return;
    }
    let mut encoded = Vec::with_capacity(items.len());
    for (z, tot, bm) in items {
        let mut buf = Vec::new();
        if bm.serialize_into(&mut buf).is_ok() {
            encoded.push((z, tot, bm.len(), buf));
        }
    }
    let tid = task_id.to_owned();
    let _ = catalog
        .write(move |tx| {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO task_progress(task_id, z, total, done, bitmap) VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            for (z, tot, done, blob) in encoded {
                stmt.execute(params![
                    tid,
                    z,
                    i64::try_from(tot).unwrap_or(i64::MAX),
                    i64::try_from(done).unwrap_or(i64::MAX),
                    blob
                ])?;
            }
            Ok(())
        })
        .await;
}
