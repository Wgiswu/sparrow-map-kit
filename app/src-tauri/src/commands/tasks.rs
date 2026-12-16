//! 估算与下载任务生命周期命令。

use crate::state::AppState;
use smk_core::{AppError, ErrorCode, TaskKind};
use smk_geo::AreaSpec;
use smk_jobs::{TaskDetail, TaskSummary};
use smk_tiles::{EstimateResult, TileTaskSpec, cover_estimate, retry_failed_task};
use tauri::State;

/// 计算覆盖瓦片数，可选网络抽样估算大小与耗时。
#[tauri::command]
#[specta::specta]
pub async fn cover_estimate_cmd(
    state: State<'_, AppState>,
    source_id: String,
    area: AreaSpec,
    zooms: Vec<u8>,
    sample: bool,
) -> Result<EstimateResult, AppError> {
    let src = state
        .sources
        .get(&source_id)
        .ok_or_else(|| AppError::new(ErrorCode::NotFound, format!("图源 {source_id} 不存在")))?;
    let eff_conc = src.limits.concurrency.max(1);
    cover_estimate(
        &src,
        &area,
        &zooms,
        sample,
        &state.http,
        &state.creds,
        Some(&state.estimate_cache),
        eff_conc,
    )
    .await
}

/// 创建瓦片下载任务，并可选立即启动。
#[tauri::command]
#[specta::specta]
pub async fn task_create_tiles(
    state: State<'_, AppState>,
    spec: TileTaskSpec,
    start: bool,
) -> Result<TaskSummary, AppError> {
    let spec_json = serde_json::to_string(&spec).map_err(AppError::internal)?;
    let summary = state
        .jobs
        .create(TaskKind::Tiles, &spec.name, spec_json)
        .await?;
    if start {
        return state.jobs.start(&summary.id).await;
    }
    Ok(summary)
}

/// 启动任务。
#[tauri::command]
#[specta::specta]
pub async fn task_start(state: State<'_, AppState>, id: String) -> Result<TaskSummary, AppError> {
    state.jobs.start(&id).await
}

/// 暂停任务。
#[tauri::command]
#[specta::specta]
pub async fn task_pause(state: State<'_, AppState>, id: String) -> Result<TaskSummary, AppError> {
    state.jobs.pause(&id).await
}

/// 恢复任务。
#[tauri::command]
#[specta::specta]
pub async fn task_resume(state: State<'_, AppState>, id: String) -> Result<TaskSummary, AppError> {
    state.jobs.resume(&id).await
}

/// 取消任务。
#[tauri::command]
#[specta::specta]
pub async fn task_cancel(state: State<'_, AppState>, id: String) -> Result<TaskSummary, AppError> {
    state.jobs.cancel(&id).await
}

/// 删除任务（可选同时删除关联数据文件）。
#[tauri::command]
#[specta::specta]
pub async fn task_delete(
    state: State<'_, AppState>,
    id: String,
    delete_data: bool,
) -> Result<(), AppError> {
    state.jobs.delete(&id, delete_data).await
}

/// 查询任务列表。
#[tauri::command]
#[specta::specta]
pub async fn task_list(
    state: State<'_, AppState>,
    kind: Option<TaskKind>,
) -> Result<Vec<TaskSummary>, AppError> {
    state.jobs.list(kind).await
}

/// 查询任务详情。
#[tauri::command]
#[specta::specta]
pub async fn task_detail(state: State<'_, AppState>, id: String) -> Result<TaskDetail, AppError> {
    state.jobs.detail(&id).await
}

/// 对含错完成或暂停任务重试失败瓦片。
#[tauri::command]
#[specta::specta]
pub async fn task_retry_failed(
    state: State<'_, AppState>,
    id: String,
) -> Result<TaskSummary, AppError> {
    retry_failed_task(&state.jobs, &id).await
}
