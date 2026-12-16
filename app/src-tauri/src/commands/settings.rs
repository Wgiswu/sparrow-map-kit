//! 设置读写与工作区路径更新命令。

use crate::state::AppState;
use smk_core::{AppError, Settings};
use smk_store::set_workspace_dir;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::State;

/// 读取当前全局设置。
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)]
pub fn settings_get(state: State<'_, AppState>) -> Result<Settings, AppError> {
    Ok((*state.settings.load_full()).clone())
}

/// 局部更新全局设置（深度合并 → 校验 → 持久化 → 广播通知）。
#[tauri::command]
#[specta::specta]
pub async fn settings_set(
    state: State<'_, AppState>,
    patch: serde_json::Value,
) -> Result<Settings, AppError> {
    let updated = state
        .catalog
        .patch_settings(patch)
        .await
        .map_err(AppError::from)?;
    let arc = Arc::new(updated.clone());
    state.settings.store(Arc::clone(&arc));
    let _ = state.settings_tx.send(arc);
    let _ = state
        .max_running_tx
        .send(updated.download.max_running_tasks);
    Ok(updated)
}

/// 更改工作区目录（写入 `bootstrap.json`，需重启生效）。
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)]
pub fn workspace_set(state: State<'_, AppState>, dir: String) -> Result<(), AppError> {
    set_workspace_dir(&state.paths.bootstrap_file, &PathBuf::from(dir)).map_err(AppError::from)
}
