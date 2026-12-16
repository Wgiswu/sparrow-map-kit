//! 代理连通性测试命令。

use crate::state::AppState;
use smk_core::AppError;
use smk_net::ProxyTestResult;
use tauri::State;

/// 使用当前网络/代理配置测试访问目标 URL。
#[tauri::command]
#[specta::specta]
pub async fn proxy_test(
    state: State<'_, AppState>,
    url: Option<String>,
) -> Result<ProxyTestResult, AppError> {
    Ok(state.http.proxy_test(url.as_deref()).await)
}
