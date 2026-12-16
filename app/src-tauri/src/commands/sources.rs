//! 图源管理与测试 IPC 命令。

use crate::state::AppState;
use smk_core::AppError;
use smk_tiles::{SourceInfo, SourceTestResult};
use tauri::State;

/// 列出全部内置和用户图源。
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)]
pub fn sources_list(state: State<'_, AppState>) -> Result<Vec<SourceInfo>, AppError> {
    Ok(state.sources.list(&state.creds))
}

/// 读取图源 TOML 文本。
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)]
pub fn source_get_toml(state: State<'_, AppState>, id: String) -> Result<String, AppError> {
    state.sources.get_toml(&id)
}

/// 新增或更新自定义图源 TOML。
#[tauri::command]
#[specta::specta]
pub async fn source_upsert(
    state: State<'_, AppState>,
    toml: String,
) -> Result<SourceInfo, AppError> {
    state.sources.upsert(&toml, &state.creds).await
}

/// 删除自定义图源或重置覆盖的内置图源。
#[tauri::command]
#[specta::specta]
pub async fn source_delete(state: State<'_, AppState>, id: String) -> Result<(), AppError> {
    state.sources.delete(&id).await
}

/// 启用或禁用图源。
#[tauri::command]
#[specta::specta]
pub async fn source_set_enabled(
    state: State<'_, AppState>,
    id: String,
    enabled: bool,
) -> Result<(), AppError> {
    state.sources.set_enabled(&id, enabled).await
}

/// 收藏或取消收藏图源。
#[tauri::command]
#[specta::specta]
pub async fn source_set_favorite(
    state: State<'_, AppState>,
    id: String,
    favorite: bool,
) -> Result<(), AppError> {
    state.sources.set_favorite(&id, favorite).await
}

/// 测试单张瓦片请求（返回脱敏 URL）。
#[tauri::command]
#[specta::specta]
pub async fn source_test(
    state: State<'_, AppState>,
    id: String,
    z: u8,
    x: u32,
    y: u32,
) -> Result<SourceTestResult, AppError> {
    state
        .sources
        .test_tile(&id, z, x, y, &state.http, &state.creds)
        .await
}
