//! 大图拼接导出（COG / GeoTIFF / PNG / JPEG + GCJ-02 纠偏）命令。

use crate::state::AppState;
use smk_core::{AppError, ErrorCode, TaskKind};
use smk_jobs::TaskSummary;
use smk_tiles::{
    ExportCheck, MosaicExportSpec, TerrainExportCheck, TerrainExportSpec,
    export_mosaic_check as check_mosaic, export_terrain_check as check_terrain, get_dataset,
};
use tauri::State;

/// 预估拼接导出像素尺寸、体积与内存预算，并在超限时返回 `TOO_LARGE`。
#[tauri::command]
#[specta::specta]
pub async fn export_mosaic_check(
    state: State<'_, AppState>,
    spec: MosaicExportSpec,
) -> Result<ExportCheck, AppError> {
    let budget_mb = state.settings.load_full().export.memory_budget_mb;
    check_mosaic(&state.catalog, &spec, budget_mb).await
}

/// 校验并创建大图拼接导出任务（可选立即开始）。
#[tauri::command]
#[specta::specta]
pub async fn export_mosaic_create(
    state: State<'_, AppState>,
    spec: MosaicExportSpec,
    start_now: Option<bool>,
) -> Result<TaskSummary, AppError> {
    if spec.output_path.trim().is_empty() {
        return Err(AppError::new(
            ErrorCode::InvalidArgument,
            "请选择导出文件保存路径",
        ));
    }

    let budget_mb = state.settings.load_full().export.memory_budget_mb;
    let _check = check_mosaic(&state.catalog, &spec, budget_mb).await?;
    let ds = get_dataset(&state.catalog, &spec.dataset_id).await?;

    let gcj_suffix = if spec.correct_gcj.is_some() {
        "·WGS84纠偏"
    } else {
        ""
    };
    let name = format!(
        "导出-{}-z{} ({}{})",
        ds.title,
        spec.zoom,
        spec.format.label(),
        gcj_suffix
    );
    let spec_json = serde_json::to_string(&spec).map_err(AppError::internal)?;
    let summary = state
        .jobs
        .create(TaskKind::Export, &name, spec_json)
        .await?;

    if start_now.unwrap_or(true) {
        return state.jobs.start(&summary.id).await;
    }
    Ok(summary)
}

/// 预检 Cesium Quantized-Mesh 1.0 离线 3D 地形导出规模，不写磁盘。
#[tauri::command]
#[specta::specta]
pub async fn export_terrain_check(
    state: State<'_, AppState>,
    spec: TerrainExportSpec,
) -> Result<TerrainExportCheck, AppError> {
    check_terrain(&state.catalog, &spec).await
}

/// 校验并创建 Cesium Quantized-Mesh 1.0 离线 3D 地形导出任务（可选立即开始）。
#[tauri::command]
#[specta::specta]
pub async fn export_terrain_create(
    state: State<'_, AppState>,
    spec: TerrainExportSpec,
    start_now: Option<bool>,
) -> Result<TaskSummary, AppError> {
    if spec.output_dir.trim().is_empty() {
        return Err(AppError::new(
            ErrorCode::InvalidArgument,
            "请选择 Cesium 地形输出目录",
        ));
    }

    let _check = check_terrain(&state.catalog, &spec).await?;
    let ds = get_dataset(&state.catalog, &spec.dataset_id).await?;
    let name = format!(
        "导出地形-{}-z0~z{} (Cesium .terrain)",
        ds.title, spec.max_zoom
    );
    let spec_json = serde_json::to_string(&spec).map_err(AppError::internal)?;
    let summary = state
        .jobs
        .create(TaskKind::Export, &name, spec_json)
        .await?;

    if start_now.unwrap_or(true) {
        return state.jobs.start(&summary.id).await;
    }
    Ok(summary)
}
