//! 系统信息、系统资源采集、前端日志转发与路径打开命令。

use crate::state::AppState;
use serde::Serialize;
use smk_core::{AppError, ErrorCode, LogLevel};
use std::path::Path;
use sysinfo::ProcessesToUpdate;
use tauri::State;
use tauri_plugin_opener::OpenerExt;

/// 应用基本信息。
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    /// 应用名称
    pub name: String,
    /// 版本号
    pub version: String,
    /// 构建日期
    pub build_date: String,
    /// Tauri 版本
    pub tauri_version: String,
    /// WebView2 / WebView 版本
    pub webview_version: String,
    /// 当前工作区路径
    pub workspace_dir: String,
    /// 日志目录路径
    pub log_dir: String,
}

/// 实时系统与进程指标。
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SystemStats {
    /// 当前进程 CPU 使用率（%）
    pub cpu_percent: f32,
    /// 当前进程常驻内存（字节）
    pub mem_rss_bytes: u64,
    /// 接收速率（字节/秒）
    pub net_rx_bps: u64,
    /// 发送速率（字节/秒）
    pub net_tx_bps: u64,
}

/// 查询应用版本、WebView 版本与目录路径。
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)]
pub fn app_info(state: State<'_, AppState>) -> Result<AppInfo, AppError> {
    let wv = tauri::webview_version().unwrap_or_else(|_| "unknown".to_owned());
    Ok(AppInfo {
        name: "麻雀地图工具箱".to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        build_date: option_env!("SMK_BUILD_DATE")
            .unwrap_or("2026-12-11")
            .to_owned(),
        tauri_version: tauri::VERSION.to_owned(),
        webview_version: wv,
        workspace_dir: state.paths.workspace_dir.to_string_lossy().into_owned(),
        log_dir: state.paths.logs_dir.to_string_lossy().into_owned(),
    })
}

/// 查询当前进程 CPU、内存和网络吞吐统计。
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)]
pub fn system_stats(state: State<'_, AppState>) -> Result<SystemStats, AppError> {
    let mut guard = state.sys.lock();
    let (sys, nets) = &mut *guard;
    let pid = sysinfo::Pid::from_u32(std::process::id());
    sys.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
    nets.refresh(false);

    let (cpu_percent, mem_rss_bytes) = sys
        .process(pid)
        .map_or((0.0, 0), |p| (p.cpu_usage(), p.memory()));

    let mut rx_bps = 0u64;
    let mut tx_bps = 0u64;
    for data in nets.values() {
        rx_bps = rx_bps.saturating_add(data.received());
        tx_bps = tx_bps.saturating_add(data.transmitted());
    }

    Ok(SystemStats {
        cpu_percent,
        mem_rss_bytes,
        net_rx_bps: rx_bps,
        net_tx_bps: tx_bps,
    })
}

/// 记录来自前端的日志（`target = "frontend"`）。
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)]
pub fn log_frontend(level: LogLevel, msg: String) -> Result<(), AppError> {
    match level {
        LogLevel::Debug => tracing::debug!(target: "frontend", "{msg}"),
        LogLevel::Info => tracing::info!(target: "frontend", "{msg}"),
        LogLevel::Warn => tracing::warn!(target: "frontend", "{msg}"),
        LogLevel::Error => tracing::error!(target: "frontend", "{msg}"),
    }
    Ok(())
}

/// 在系统资源管理器中打开目录或定位文件。
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)]
pub fn open_path(app: tauri::AppHandle, path: String) -> Result<(), AppError> {
    let p = Path::new(&path);
    if !p.exists() {
        return Err(AppError::new(ErrorCode::NotFound, "目标路径不存在").with_detail(path));
    }
    if p.is_file() {
        app.opener().reveal_item_in_dir(p).map_err(|e| {
            AppError::new(ErrorCode::Io, "无法在资源管理器中定位文件").with_detail(e.to_string())
        })
    } else {
        app.opener()
            .open_path(path, None::<&str>)
            .map_err(|e| AppError::new(ErrorCode::Io, "无法打开目录").with_detail(e.to_string()))
    }
}
