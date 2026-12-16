//! 凭据管理命令（永不向前端返回明文）。

use crate::state::AppState;
use smk_core::AppError;
use smk_tiles::CredentialStatus;
use tauri::State;

/// 设置凭据。
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)]
pub fn credential_set(
    state: State<'_, AppState>,
    name: String,
    secret: String,
) -> Result<(), AppError> {
    state.creds.set(&name, &secret)
}

/// 查询全部凭据是否已配置。
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)]
pub fn credential_status(state: State<'_, AppState>) -> Result<Vec<CredentialStatus>, AppError> {
    Ok(state.creds.status())
}

/// 删除凭据。
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)]
pub fn credential_delete(state: State<'_, AppState>, name: String) -> Result<(), AppError> {
    state.creds.delete(&name)
}
