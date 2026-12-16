//! 本地 HTTP 瓦片服务控制命令（XYZ / TileJSON / OGC WMTS）。

use crate::state::AppState;
use smk_core::AppError;
use smk_serve::ServerStatus;
use tauri::State;

/// 启动（或按新配置重启）本地只读 HTTP 瓦片服务。
#[tauri::command]
#[specta::specta]
pub async fn server_start(
    state: State<'_, AppState>,
    port: Option<u16>,
    lan: Option<bool>,
) -> Result<ServerStatus, AppError> {
    let cur = state.settings.load_full();
    let bind_port = port.unwrap_or(cur.server.port);
    let bind_lan = lan.unwrap_or(cur.server.lan);
    state.local_server.start(bind_port, bind_lan).await
}

/// 优雅停止本地 HTTP 瓦片服务并释放端口。
#[tauri::command]
#[specta::specta]
pub async fn server_stop(state: State<'_, AppState>) -> Result<ServerStatus, AppError> {
    state.local_server.stop().await;
    Ok(state.local_server.status())
}

/// 查询当前本地 HTTP 瓦片服务运行状态。
#[tauri::command]
#[specta::specta]
#[must_use]
#[allow(clippy::needless_pass_by_value)]
pub fn server_status(state: State<'_, AppState>) -> ServerStatus {
    state.local_server.status()
}
