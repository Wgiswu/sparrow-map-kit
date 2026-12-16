//! 大图拼接导出任务框架（`ExportJob`）、预估检查（`export_mosaic_check`）与 GCJ-02 → WGS84 纠偏协调。

pub mod band;
pub mod cog;
pub mod dem;
pub mod png_jpeg;
pub mod source;
pub mod terrain;

pub use band::GcjCorrection;
pub use dem::{DEM_NODATA, DemEncoding};
pub use source::TileDataSource;
pub use terrain::{TerrainExportCheck, TerrainExportJob, TerrainExportSpec, export_terrain_check};

use crate::datasets::{DatasetInfo, get_dataset};
use crate::export::band::{
    BandStream, BandStyle, BandWindow, DirectBandReader, GcjCorrectedBandReader,
    build_pixel_clip_mask,
};
use crate::export::cog::{CogSampleKind, StreamingCogWriter};
use crate::export::dem::decode_rgba_band_to_f32_bytes_repaired;
use crate::export::png_jpeg::{BufferedJpegWriter, StreamingPngWriter, write_world_and_prj};
use serde::{Deserialize, Serialize};
use smk_core::{AppError, DatasetId, Datum, ErrorCode, Settings, TaskKind};
use smk_geo::{
    AreaSpec, LngLat, MAX_MERC, TileCoord, TileMatrixSet, TmsId, cover_area, gcj02_to_wgs84,
    tile_bounds_lnglat, tile_of,
};
use smk_jobs::{Job, JobContext, JobManager, JobOutcome};
use smk_store::Catalog;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::watch;

const TILE_PX: u32 = 256;
const JPEG_MAX_DIM: u32 = 65_535;

/// 大图拼接输出格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum MosaicFormat {
    /// Cloud Optimized GeoTIFF（256×256 分块 + 自动金字塔 + EPSG:3857）
    #[default]
    Cog,
    /// 分块 GeoTIFF（无金字塔，EPSG:3857）
    GeoTiff,
    /// 无损流式 PNG（附带 `.pgw` 与 `.prj`）
    Png,
    /// JPEG（附带 `.jgw` 与 `.prj`）
    Jpeg,
    /// 真实海拔 Float32 DEM COG（单波段米制高程 + 金字塔 + `GDAL_NODATA=-9999` + EPSG:3857）
    DemCog,
    /// 真实海拔 Float32 DEM GeoTIFF（单波段米制高程，无金字塔）
    DemGeoTiff,
}

impl MosaicFormat {
    /// 默认推荐扩展名。
    #[must_use]
    pub const fn default_ext(self) -> &'static str {
        match self {
            Self::Cog | Self::GeoTiff | Self::DemCog | Self::DemGeoTiff => "tif",
            Self::Png => "png",
            Self::Jpeg => "jpg",
        }
    }

    /// 中文显示名称。
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Cog => "GeoTIFF / COG",
            Self::GeoTiff => "GeoTIFF",
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::DemCog => "DEM COG (Float32)",
            Self::DemGeoTiff => "DEM GeoTIFF (Float32)",
        }
    }

    /// 是否为 Float32 高程 DEM 格式。
    #[must_use]
    pub const fn is_dem(self) -> bool {
        matches!(self, Self::DemCog | Self::DemGeoTiff)
    }
}

/// 大图拼接导出任务规格。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct MosaicExportSpec {
    /// 目标离线数据集 ID
    pub dataset_id: DatasetId,
    /// 导出的单一缩放级别
    pub zoom: u8,
    /// 输出格式
    pub format: MosaicFormat,
    /// JPEG 质量（50–100，仅 `format == Jpeg` 时生效）
    #[serde(default = "default_jpeg_quality")]
    pub jpeg_quality: u8,
    /// 高程瓦片解码方式（仅 `DemCog` / `DemGeoTiff` 时生效，默认 `Terrarium`）
    #[serde(default)]
    pub dem_encoding: Option<DemEncoding>,
    /// 是否按数据集内嵌区域多边形精确裁剪（透明填充外部）
    #[serde(default)]
    pub clip_to_area: bool,
    /// 可选自定义裁剪多边形（留空且 `clip_to_area = true` 时自动尝试读取数据集内嵌边界）
    #[serde(default)]
    pub clip_area: Option<AreaSpec>,
    /// 背景色 RGBA（PNG/GeoTIFF/COG 默认透明 `[0,0,0,0]`，JPEG 默认纯白 `[255,255,255,255]`）
    #[serde(default)]
    pub background: Option<[u8; 4]>,
    /// GCJ-02 → WGS84 纠偏模式（仅当数据集基准为 `GCJ02` 时有效）
    #[serde(default)]
    pub correct_gcj: Option<GcjCorrection>,
    /// 输出文件绝对路径
    pub output_path: String,
}

const fn default_jpeg_quality() -> u8 {
    90
}

/// 导出预检结果（纯计算，不写磁盘）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct ExportCheck {
    /// 输出像素宽度
    pub width_px: u32,
    /// 输出像素高度
    pub height_px: u32,
    /// 瓦片列数
    pub tile_cols: u32,
    /// 瓦片行数
    pub tile_rows: u32,
    /// 预计处理的瓦片总数
    pub total_tiles: u64,
    /// 粗估输出文件体积（字节）
    pub est_output_bytes: u64,
    /// 预估峰值内存（字节）
    pub est_memory_bytes: u64,
    /// 风险或建议提示
    pub warnings: Vec<String>,
    /// 数据集中实际可用的全部缩放级别
    pub available_zooms: Vec<u8>,
    /// 数据集是否包含内嵌区域多边形（可用于精确裁剪）
    pub has_embedded_area: bool,
}

/// 规划完成的拼接参数。
#[derive(Debug, Clone)]
pub struct MosaicPlan {
    /// 缩放级别
    pub z: u8,
    /// 输出瓦片列起点（含）
    pub x0: u32,
    /// 输出瓦片行起点（含）
    pub y0: u32,
    /// 输出瓦片列终点（含）
    pub x1: u32,
    /// 输出瓦片行终点（含）
    pub y1: u32,
    /// 输出总像素宽
    pub width_px: u32,
    /// 输出总像素高
    pub height_px: u32,
    /// WebMercator 米/像素分辨率
    pub res: f64,
    /// 左上角东向坐标（EPSG:3857）
    pub minx: f64,
    /// 左上角北向坐标（EPSG:3857）
    pub maxy: f64,
    /// 实际使用的裁剪多边形（已对齐至输出网格基准）
    pub clip_area: Option<AreaSpec>,
    /// 数据集基准
    pub source_datum: Datum,
    /// 数据集中可用的全部级别
    pub available_zooms: Vec<u8>,
    /// 是否包含内嵌区域
    pub has_embedded_area: bool,
}

/// 查询指定数据集中实际存在的缩放级别与内嵌边界状态。
pub async fn dataset_tile_zooms(
    catalog: &Catalog,
    dataset_id: &str,
) -> Result<(Vec<u8>, bool), AppError> {
    let ds = get_dataset(catalog, dataset_id).await?;
    let path = PathBuf::from(&ds.path);
    let fmt = ds.format.clone();
    let layout = ds.tile_layout;
    tokio::task::spawn_blocking(move || {
        let src = TileDataSource::open_with_layout(&path, fmt.as_deref(), layout)?;
        let zooms = src.zooms()?;
        let has_area = src.embedded_area().is_some();
        Ok((zooms, has_area))
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))?
}

/// 仅执行拼接规划与内存/尺寸安全检查，不写文件。
pub async fn export_mosaic_check(
    catalog: &Catalog,
    spec: &MosaicExportSpec,
    memory_budget_mb: u32,
) -> Result<ExportCheck, AppError> {
    let ds = get_dataset(catalog, &spec.dataset_id).await?;
    let spec_clone = spec.clone();
    tokio::task::spawn_blocking(move || {
        let src = TileDataSource::open_with_layout(
            Path::new(&ds.path),
            ds.format.as_deref(),
            ds.tile_layout,
        )?;
        let (plan, check) = build_plan_and_check(&ds, &src, &spec_clone, memory_budget_mb)?;
        let _ = plan;
        Ok(check)
    })
    .await
    .map_err(|e| AppError::internal(e.to_string()))?
}

fn build_plan_and_check(
    ds: &DatasetInfo,
    src: &TileDataSource,
    spec: &MosaicExportSpec,
    memory_budget_mb: u32,
) -> Result<(MosaicPlan, ExportCheck), AppError> {
    if spec.zoom > 22 {
        return Err(AppError::new(
            ErrorCode::InvalidArgument,
            "拼接导出最大支持缩放级别 z22",
        ));
    }

    let source_datum = ds.datum.unwrap_or(Datum::Wgs84);
    if spec.correct_gcj.is_some() && source_datum != Datum::Gcj02 {
        return Err(AppError::new(
            ErrorCode::InvalidArgument,
            format!(
                "当前数据集坐标基准为 {source_datum}，仅 GCJ02 数据集支持 GCJ-02 → WGS84 纠偏导出"
            ),
        ));
    }

    let available_zooms = src.zooms()?;
    if available_zooms.is_empty() {
        return Err(AppError::new(
            ErrorCode::InvalidArgument,
            "该数据集中未检测到任何瓦片，无法拼接导出",
        ));
    }
    if !available_zooms.contains(&spec.zoom) {
        return Err(AppError::new(
            ErrorCode::InvalidArgument,
            format!("该数据集不包含 z{} 级瓦片，请选择已有级别", spec.zoom),
        ));
    }

    let embedded_area = src.embedded_area();
    let has_embedded_area = embedded_area.is_some();

    let raw_clip_area = if spec.clip_to_area {
        spec.clip_area.clone().or(embedded_area)
    } else {
        None
    };

    let output_datum = if spec.correct_gcj.is_some() {
        Datum::Wgs84
    } else {
        source_datum
    };

    let aligned_clip_area = raw_clip_area.map(|mut a| {
        if a.datum != output_datum {
            a.geometry = smk_geo::convert_multipolygon(&a.geometry, a.datum, output_datum);
            a.datum = output_datum;
        }
        a
    });

    // 计算输出瓦片范围 (x0, y0, x1, y1)
    let (x0, y0, x1, y1) = if let Some(ref clip) = aligned_clip_area {
        let tms = TileMatrixSet::get(TmsId::WebMercatorQuad);
        let spans = cover_area(clip, tms, output_datum, spec.zoom).map_err(|e| {
            AppError::new(
                ErrorCode::InvalidArgument,
                format!("计算裁剪区域覆盖失败: {e}"),
            )
        })?;
        spans.bbox().ok_or_else(|| {
            AppError::new(ErrorCode::InvalidArgument, "裁剪区域在目标级别无有效覆盖")
        })?
    } else {
        let (sx0, sy0, sx1, sy1) = src
            .tile_bbox(spec.zoom)?
            .ok_or_else(|| AppError::new(ErrorCode::InvalidArgument, "目标级别下没有可拼接瓦片"))?;
        if spec.correct_gcj.is_some() {
            // 将 GCJ 瓦片外包角点反算到 WGS84 网格
            let nw_gcj = tile_bounds_lnglat(TileCoord {
                z: spec.zoom,
                x: sx0,
                y: sy0,
            });
            let se_gcj = tile_bounds_lnglat(TileCoord {
                z: spec.zoom,
                x: sx1,
                y: sy1,
            });
            let nw_wgs = gcj02_to_wgs84(LngLat {
                lng: nw_gcj[0],
                lat: nw_gcj[3],
            });
            let se_wgs = gcj02_to_wgs84(LngLat {
                lng: se_gcj[2],
                lat: se_gcj[1],
            });
            let t_nw = tile_of(nw_wgs, spec.zoom);
            let t_se = tile_of(se_wgs, spec.zoom);
            (
                t_nw.x.min(t_se.x),
                t_nw.y.min(t_se.y),
                t_nw.x.max(t_se.x),
                t_nw.y.max(t_se.y),
            )
        } else {
            (sx0, sy0, sx1, sy1)
        }
    };

    let tile_cols = x1 - x0 + 1;
    let tile_rows = y1 - y0 + 1;
    let width_u64 = u64::from(tile_cols) * u64::from(TILE_PX);
    let height_u64 = u64::from(tile_rows) * u64::from(TILE_PX);
    let width_px = u32::try_from(width_u64).map_err(|_| {
        AppError::new(
            ErrorCode::TooLarge,
            "输出像素宽度超出 32 位上限，请降低缩放级别",
        )
    })?;
    let height_px = u32::try_from(height_u64).map_err(|_| {
        AppError::new(
            ErrorCode::TooLarge,
            "输出像素高度超出 32 位上限，请降低缩放级别",
        )
    })?;

    let budget_bytes = u64::from(memory_budget_mb.max(128)) * 1024 * 1024;
    let band_bytes = width_u64
        .saturating_mul(u64::from(TILE_PX))
        .saturating_mul(4);

    let est_memory_bytes = match spec.format {
        MosaicFormat::Png | MosaicFormat::GeoTiff | MosaicFormat::DemGeoTiff => {
            band_bytes.saturating_mul(2)
        }
        MosaicFormat::Cog | MosaicFormat::DemCog => band_bytes.saturating_mul(5),
        MosaicFormat::Jpeg => width_u64.saturating_mul(height_u64).saturating_mul(3),
    };

    if spec.format == MosaicFormat::Jpeg && (width_px > JPEG_MAX_DIM || height_px > JPEG_MAX_DIM) {
        return Err(AppError::new(
            ErrorCode::TooLarge,
            format!(
                "JPEG 最大边长不能超过 {JPEG_MAX_DIM} px（当前 {width_px}×{height_px}），请改用 GeoTIFF / COG 格式或降低级别"
            ),
        ));
    }
    if est_memory_bytes > budget_bytes {
        let need_mb = est_memory_bytes / (1024 * 1024) + 1;
        let advice = if spec.format == MosaicFormat::Jpeg {
            "请改用流式 GeoTIFF / COG 或 PNG 格式，或降低级别"
        } else {
            "请降低缩放级别，或在系统设置中适当调大「导出内存预算」"
        };
        return Err(AppError::new(
            ErrorCode::TooLarge,
            format!("预计内存占用约 {need_mb} MB，超出当前预算 {memory_budget_mb} MB；{advice}"),
        ));
    }

    let total_tiles = u64::from(tile_cols) * u64::from(tile_rows);
    let raw_rgba_bytes = width_u64.saturating_mul(height_u64).saturating_mul(4);
    let est_output_bytes = match spec.format {
        MosaicFormat::Jpeg => raw_rgba_bytes / 10,
        MosaicFormat::Png | MosaicFormat::GeoTiff | MosaicFormat::DemGeoTiff => raw_rgba_bytes / 3,
        MosaicFormat::Cog | MosaicFormat::DemCog => (raw_rgba_bytes * 4) / 9, // 约 +33% 金字塔开销
    }
    .max(4096);

    let mut warnings = Vec::new();
    if width_px >= 20_000 || height_px >= 20_000 {
        warnings.push(format!(
            "输出尺寸较大（{width_px} × {height_px} px），推荐使用 GeoTIFF / COG 格式以便 QGIS 秒开缩放。"
        ));
    }
    if spec.correct_gcj.is_some() {
        warnings.push(
            "已启用 GCJ-02 → WGS84 纠偏重采样；若原始下载区域未外扩 1 圈瓦片，最外侧边缘可能出现少量透明像素。".to_owned(),
        );
    }

    let world_px = 256.0 * f64::from(1u32 << spec.zoom);
    let res = (2.0 * MAX_MERC) / world_px;
    let minx = -MAX_MERC + f64::from(x0) * 256.0 * res;
    let maxy = MAX_MERC - f64::from(y0) * 256.0 * res;

    let plan = MosaicPlan {
        z: spec.zoom,
        x0,
        y0,
        x1,
        y1,
        width_px,
        height_px,
        res,
        minx,
        maxy,
        clip_area: aligned_clip_area,
        source_datum,
        available_zooms: available_zooms.clone(),
        has_embedded_area,
    };

    let check = ExportCheck {
        width_px,
        height_px,
        tile_cols,
        tile_rows,
        total_tiles,
        est_output_bytes,
        est_memory_bytes,
        warnings,
        available_zooms,
        has_embedded_area,
    };

    Ok((plan, check))
}

/// 导出任务共享依赖。
#[derive(Clone)]
pub struct ExportDeps {
    /// 全局设置热更新接收端（读取导出内存预算）
    pub settings: watch::Receiver<Arc<Settings>>,
}

/// 大图拼接导出后台作业（接入 `JobManager`，任务中心实时汇报进度）。
pub struct MosaicExportJob {
    spec: MosaicExportSpec,
    deps: ExportDeps,
}

impl MosaicExportJob {
    /// 从规格与依赖构造作业实例。
    #[must_use]
    pub fn new(spec: MosaicExportSpec, deps: ExportDeps) -> Self {
        Self { spec, deps }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ExportJobPayload {
    Terrain(TerrainExportSpec),
    Mosaic(MosaicExportSpec),
}

/// 向 [`JobManager`] 注册 `TaskKind::Export` 作业工厂（统一支持大图拼接导出与 Cesium 3D 地形导出）。
pub fn register_export_job(jobs: &JobManager, deps: ExportDeps) {
    jobs.register(
        TaskKind::Export,
        Arc::new(move |spec_json: &str| {
            let payload: ExportJobPayload = serde_json::from_str(spec_json).map_err(|e| {
                AppError::new(ErrorCode::InvalidArgument, "解析导出任务规格失败")
                    .with_detail(e.to_string())
            })?;
            match payload {
                ExportJobPayload::Terrain(spec) => {
                    Ok(Arc::new(TerrainExportJob::new(spec)) as Arc<dyn Job>)
                }
                ExportJobPayload::Mosaic(spec) => {
                    Ok(Arc::new(MosaicExportJob::new(spec, deps.clone())) as Arc<dyn Job>)
                }
            }
        }),
    );
}

#[async_trait::async_trait]
impl Job for MosaicExportJob {
    async fn run(&self, ctx: JobContext) -> Result<JobOutcome, AppError> {
        let ds = get_dataset(&ctx.catalog, &self.spec.dataset_id).await?;
        let budget_mb = self.deps.settings.borrow().export.memory_budget_mb;
        let spec = self.spec.clone();
        let cancel = ctx.cancel.clone();
        let pause = ctx.pause.clone();
        let progress = ctx.progress.clone();
        let log = ctx.log.clone();

        log.info(format!(
            "开始大图拼接导出：{} · z{} · {} → {}",
            ds.title,
            spec.zoom,
            spec.format.label(),
            spec.output_path
        ));

        let outcome = tokio::task::spawn_blocking(move || {
            run_mosaic_export_blocking(&ds, &spec, budget_mb, &cancel, &pause, &progress)
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;

        match outcome {
            JobOutcome::Completed => {
                log.info(format!("拼接导出完成：{}", self.spec.output_path));
            }
            JobOutcome::Paused { .. } => {
                log.warn("拼接导出已暂停（再次启动将重新生成）");
            }
            JobOutcome::Canceled => {
                log.warn("拼接导出已取消，已清理临时文件");
            }
            JobOutcome::CompletedWithErrors => {}
        }

        Ok(outcome)
    }
}

fn run_mosaic_export_blocking(
    ds: &DatasetInfo,
    spec: &MosaicExportSpec,
    memory_budget_mb: u32,
    cancel: &tokio_util::sync::CancellationToken,
    pause: &watch::Receiver<bool>,
    progress: &smk_jobs::ProgressReporter,
) -> Result<JobOutcome, AppError> {
    let src = TileDataSource::open_with_layout(
        Path::new(&ds.path),
        ds.format.as_deref(),
        ds.tile_layout,
    )?;
    let (plan, check) = build_plan_and_check(ds, &src, spec, memory_budget_mb)?;

    let out_path = PathBuf::from(&spec.output_path);
    let partial_path = PathBuf::from(format!("{}.partial", out_path.display()));
    let default_bg = if spec.format == MosaicFormat::Jpeg {
        [255, 255, 255, 255]
    } else {
        [0, 0, 0, 0]
    };
    let bg = spec.background.unwrap_or(default_bg);
    let clip_outside = if spec.format == MosaicFormat::Jpeg {
        [bg[0], bg[1], bg[2], 255]
    } else {
        [0, 0, 0, 0]
    };
    let win = BandWindow {
        z: plan.z,
        x0: plan.x0,
        y0: plan.y0,
        x1: plan.x1,
        y1: plan.y1,
    };
    let clip_mask = plan
        .clip_area
        .as_ref()
        .and_then(|area| build_pixel_clip_mask(area, win));
    let style = BandStyle {
        background: bg,
        clip_mask,
        clip_outside,
    };

    let mut stream = if let Some(mode) = spec.correct_gcj {
        BandStream::GcjCorrected(Box::new(GcjCorrectedBandReader::new(
            &src, win, mode, style,
        )))
    } else {
        BandStream::Direct(DirectBandReader::new(&src, win, style))
    };

    let check_interrupted = || -> Option<JobOutcome> {
        if cancel.is_cancelled() {
            return Some(JobOutcome::Canceled);
        }
        if *pause.borrow() {
            return Some(JobOutcome::Paused { reason: None });
        }
        None
    };

    progress.set_current_zoom(Some(plan.z));
    progress.set_phase("exporting");

    match spec.format {
        MosaicFormat::Png => {
            progress.set_total(check.total_tiles);
            let mut writer =
                StreamingPngWriter::create(&partial_path, plan.width_px, plan.height_px)?;
            let mut done_tiles = 0u64;
            while let Some(band) = stream.next_band()? {
                if let Some(stop) = check_interrupted() {
                    drop(writer);
                    let _ = std::fs::remove_file(&partial_path);
                    return Ok(stop);
                }
                writer.write_band(&band.rgba)?;
                done_tiles += u64::from(band.tiles_count);
                progress.set_done(done_tiles);
            }
            writer.finish()?;
            atomic_replace(&partial_path, &out_path)?;
            let final_bytes = std::fs::metadata(&out_path).map_or(0, |m| m.len());
            write_world_and_prj(&out_path, "pgw", plan.res, plan.minx, plan.maxy)?;
            progress.set_done(check.total_tiles);
            progress.set_bytes(final_bytes);
        }
        MosaicFormat::Jpeg => {
            progress.set_total(check.total_tiles);
            let mut writer = BufferedJpegWriter::new(
                plan.width_px,
                plan.height_px,
                spec.jpeg_quality,
                [bg[0], bg[1], bg[2]],
            )?;
            let mut done_tiles = 0u64;
            while let Some(band) = stream.next_band()? {
                if let Some(stop) = check_interrupted() {
                    return Ok(stop);
                }
                writer.push_band(&band.rgba);
                done_tiles += u64::from(band.tiles_count);
                progress.set_done(done_tiles);
            }
            writer.finish(&partial_path)?;
            atomic_replace(&partial_path, &out_path)?;
            let final_bytes = std::fs::metadata(&out_path).map_or(0, |m| m.len());
            write_world_and_prj(&out_path, "jgw", plan.res, plan.minx, plan.maxy)?;
            progress.set_done(check.total_tiles);
            progress.set_bytes(final_bytes);
        }
        MosaicFormat::GeoTiff
        | MosaicFormat::Cog
        | MosaicFormat::DemGeoTiff
        | MosaicFormat::DemCog => {
            let with_overviews = matches!(spec.format, MosaicFormat::Cog | MosaicFormat::DemCog);
            let is_dem = spec.format.is_dem();
            let sample_kind = if is_dem {
                CogSampleKind::Float32Dem { nodata: DEM_NODATA }
            } else {
                CogSampleKind::Rgba8
            };
            let dem_encoding = spec.dem_encoding.unwrap_or_default();
            let mut writer = StreamingCogWriter::create_with_kind(
                &partial_path,
                plan.width_px,
                plan.height_px,
                plan.res,
                plan.minx,
                plan.maxy,
                with_overviews,
                sample_kind,
            )?;
            let total_units = writer.total_blocks().max(check.total_tiles);
            progress.set_total(total_units);
            let mut done_units = 0u64;
            while let Some(band) = stream.next_band()? {
                if let Some(stop) = check_interrupted() {
                    writer.abort();
                    let _ = std::fs::remove_file(&partial_path);
                    return Ok(stop);
                }
                let produced = if is_dem {
                    let bw = band.width_px as usize;
                    let bh = if bw > 0 {
                        band.rgba.len() / (bw * 4)
                    } else {
                        0
                    };
                    let f32_bytes =
                        decode_rgba_band_to_f32_bytes_repaired(&band.rgba, bw, bh, dem_encoding);
                    writer.push_band(&f32_bytes)?
                } else {
                    writer.push_band(&band.rgba)?
                };
                done_units = (done_units + produced).min(total_units);
                progress.set_done(done_units);
            }
            progress.set_phase("finalizing");
            let final_bytes = writer.finish(&partial_path)?;
            atomic_replace(&partial_path, &out_path)?;
            progress.set_done(total_units);
            progress.set_bytes(final_bytes);
        }
    }

    Ok(JobOutcome::Completed)
}

fn atomic_replace(from: &Path, to: &Path) -> Result<(), AppError> {
    if to.exists() {
        let _ = std::fs::remove_file(to);
    }
    std::fs::rename(from, to).map_err(|e| {
        AppError::new(ErrorCode::Io, "写入最终导出文件失败").with_detail(e.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datasets::insert_dataset;
    use image::{ImageEncoder, Rgba, RgbaImage, codecs::png::PngEncoder};
    use smk_core::{NullSink, now_ms};

    #[tokio::test]
    async fn export_mosaic_png_and_cog_end_to_end_from_directory_dataset() {
        let tmp = tempfile::tempdir().expect("tmp");
        let catalog = Catalog::open(&tmp.path().join("catalog.sqlite")).expect("catalog");
        let tile_root = tmp.path().join("tiles_dir");

        // 构造 2×2 的 z10 彩色瓦片目录
        for y in 386u32..=387 {
            for x in 842u32..=843 {
                let dir = tile_root.join("10").join(x.to_string());
                std::fs::create_dir_all(&dir).expect("mkdir");
                let color = Rgba([(x % 2 * 100 + 40) as u8, (y % 2 * 100 + 60) as u8, 180, 255]);
                let img = RgbaImage::from_pixel(256, 256, color);
                let mut buf = Vec::new();
                PngEncoder::new(&mut buf)
                    .write_image(img.as_raw(), 256, 256, image::ExtendedColorType::Rgba8)
                    .expect("png");
                std::fs::write(dir.join(format!("{y}.png")), buf).expect("write");
            }
        }

        let ds = DatasetInfo {
            id: "ds-exp-1".to_owned(),
            kind: crate::datasets::DatasetKind::Tiles,
            title: "测试拼接数据集".to_owned(),
            path: tile_root.to_string_lossy().into_owned(),
            exists: true,
            bytes: 1024,
            min_zoom: Some(10),
            max_zoom: Some(10),
            bounds: None,
            format: Some("png".to_owned()),
            source_id: None,
            datum: Some(Datum::Wgs84),
            tile_layout: None,
            attribution: None,
            created_at: now_ms(),
        };
        insert_dataset(&catalog, &ds).await.expect("insert");

        let png_out = tmp.path().join("out_mosaic.png");
        let spec_png = MosaicExportSpec {
            dataset_id: ds.id.clone(),
            zoom: 10,
            format: MosaicFormat::Png,
            jpeg_quality: 90,
            dem_encoding: None,
            clip_to_area: false,
            clip_area: None,
            background: None,
            correct_gcj: None,
            output_path: png_out.to_string_lossy().into_owned(),
        };

        let check = export_mosaic_check(&catalog, &spec_png, 512)
            .await
            .expect("check");
        assert_eq!(check.width_px, 512);
        assert_eq!(check.height_px, 512);
        assert_eq!(check.total_tiles, 4);

        let (_settings_tx, settings_rx) = watch::channel(Arc::new(Settings::default()));
        let (_max_tx, max_rx) = watch::channel(2u32);
        let jobs = JobManager::new(catalog.clone(), Arc::new(NullSink), max_rx);
        register_export_job(
            &jobs,
            ExportDeps {
                settings: settings_rx,
            },
        );

        let created = jobs
            .create(
                TaskKind::Export,
                "导出测试 PNG",
                serde_json::to_string(&spec_png).expect("json"),
            )
            .await
            .expect("create");
        jobs.start(&created.id).await.expect("start");

        // 等待作业完成
        for _ in 0..80 {
            let detail = jobs.detail(&created.id).await.expect("detail");
            if detail.summary.state == smk_core::TaskState::Completed {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let detail = jobs.detail(&created.id).await.expect("detail");
        assert_eq!(detail.summary.state, smk_core::TaskState::Completed);

        // 验证 PNG 尺寸与 .pgw/.prj 坐标文件
        let decoded = image::open(&png_out).expect("open png");
        assert_eq!(decoded.width(), 512);
        assert_eq!(decoded.height(), 512);
        assert!(png_out.with_extension("pgw").is_file());
        assert!(png_out.with_extension("prj").is_file());

        // 验证 COG 导出
        let cog_out = tmp.path().join("out_mosaic.tif");
        let spec_cog = MosaicExportSpec {
            format: MosaicFormat::Cog,
            output_path: cog_out.to_string_lossy().into_owned(),
            ..spec_png
        };
        let created2 = jobs
            .create(
                TaskKind::Export,
                "导出测试 COG",
                serde_json::to_string(&spec_cog).expect("json"),
            )
            .await
            .expect("create cog");
        jobs.start(&created2.id).await.expect("start cog");
        for _ in 0..80 {
            let d2 = jobs.detail(&created2.id).await.expect("detail2");
            if d2.summary.state == smk_core::TaskState::Completed {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let d2 = jobs.detail(&created2.id).await.expect("detail2");
        assert_eq!(d2.summary.state, smk_core::TaskState::Completed);
        assert!(cog_out.is_file());
        let tif_magic = std::fs::read(&cog_out).expect("read");
        assert_eq!(&tif_magic[0..4], &[b'I', b'I', 42, 0]);
    }
}
