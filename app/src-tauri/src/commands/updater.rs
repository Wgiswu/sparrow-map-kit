//! 在线自动更新检查、签名校验下载与静默安装命令。

use crate::events::{UpdateProgressEvent, UpdateProgressPayload};
use crate::state::AppState;
use serde::{Deserialize, Serialize};
use smk_core::{AppError, ErrorCode, ProxyMode};
use smk_net::resolve_effective_proxy_url;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use tauri::{AppHandle, State};
use tauri_plugin_updater::{Updater, UpdaterExt};
use tauri_specta::Event;
use url::Url;

const CHECK_TIMEOUT: Duration = Duration::from_secs(20);
const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(120);

/// 检查更新返回结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckResult {
    /// 是否存在可更新的新版本
    pub available: bool,
    /// 当前运行版本号
    pub current_version: String,
    /// 远程最新版本号
    pub version: Option<String>,
    /// 更新说明（来自 `latest.json` 的 `notes` 字段）
    pub notes: Option<String>,
    /// 发布时间（ISO-8601 字符串）
    pub pub_date: Option<String>,
    /// 安装包下载地址（用于展示或异常回退）
    pub download_url: Option<String>,
}

fn build_updater(app: &AppHandle, state: &AppState) -> Result<Updater, AppError> {
    let settings = state.settings.load_full();
    let mut builder = app.updater_builder().timeout(CHECK_TIMEOUT);

    match settings.net.proxy.mode {
        ProxyMode::None => {
            builder = builder.no_proxy();
        }
        ProxyMode::System | ProxyMode::Http | ProxyMode::Socks5 => {
            if let Some(raw_proxy) = resolve_effective_proxy_url(&settings) {
                match Url::parse(&raw_proxy) {
                    Ok(proxy_url) => {
                        builder = builder.proxy(proxy_url);
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "更新器解析代理地址失败，已回退默认网络路径");
                    }
                }
            }
        }
    }

    builder.build().map_err(|e| {
        AppError::new(ErrorCode::Internal, "初始化在线更新组件失败").with_detail(e.to_string())
    })
}

fn map_updater_error(action: &str, err: &tauri_plugin_updater::Error) -> AppError {
    let detail = err.to_string();
    let lower = detail.to_ascii_lowercase();
    if lower.contains("signature") || lower.contains("pubkey") || lower.contains("minisign") {
        return AppError::new(
            ErrorCode::InvalidArgument,
            format!("{action}失败：安装包数字签名校验未通过，已中止安装"),
        )
        .with_detail(detail);
    }
    if lower.contains("timeout")
        || lower.contains("timed out")
        || lower.contains("connect")
        || lower.contains("dns")
        || lower.contains("network")
        || lower.contains("reqwest")
        || lower.contains("status")
    {
        return AppError::new(
            ErrorCode::Network,
            format!(
                "{action}失败：无法连接更新源，如在国内网络请在「设置 → 网络与代理」开启代理后重试"
            ),
        )
        .with_detail(detail);
    }
    AppError::new(ErrorCode::Internal, format!("{action}失败")).with_detail(detail)
}

/// 检查 GitHub Releases 是否存在已签名的新版本。
#[tauri::command]
#[specta::specta]
pub async fn update_check(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<UpdateCheckResult, AppError> {
    let current_version = app.package_info().version.to_string();
    let updater = build_updater(&app, &state)?;

    let found = updater
        .check()
        .await
        .map_err(|e| map_updater_error("检查更新", &e))?;

    let mut slot = state.pending_update.lock().await;
    if let Some(update) = found {
        let pub_date = update
            .raw_json
            .get("pub_date")
            .and_then(serde_json::Value::as_str)
            .map(ToOwned::to_owned)
            .or_else(|| update.date.map(|d| d.to_string()));
        let res = UpdateCheckResult {
            available: true,
            current_version,
            version: Some(update.version.clone()),
            notes: update.body.clone(),
            pub_date,
            download_url: Some(update.download_url.to_string()),
        };
        *slot = Some(update);
        Ok(res)
    } else {
        *slot = None;
        Ok(UpdateCheckResult {
            available: false,
            current_version,
            version: None,
            notes: None,
            pub_date: None,
            download_url: None,
        })
    }
}

struct BusyGuard<'a>(&'a std::sync::atomic::AtomicBool);

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// 下载并校验新版安装包，随后静默启动安装程序并自动重启应用。
#[tauri::command]
#[specta::specta]
pub async fn update_download_and_install(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), AppError> {
    if state
        .update_in_progress
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err(AppError::new(
            ErrorCode::InvalidState,
            "正在下载或安装更新，请稍候",
        ));
    }
    let _guard = BusyGuard(&state.update_in_progress);

    let update = {
        let cached = state.pending_update.lock().await.clone();
        if let Some(u) = cached {
            u
        } else {
            let updater = build_updater(&app, &state)?;
            updater
                .check()
                .await
                .map_err(|e| map_updater_error("检查更新", &e))?
                .ok_or_else(|| AppError::new(ErrorCode::NotFound, "当前已是最新版本，无需更新"))?
        }
    };

    let _ = UpdateProgressEvent(UpdateProgressPayload {
        stage: "downloading".to_owned(),
        downloaded_bytes: 0,
        total_bytes: None,
    })
    .emit(&app);

    let app_for_chunk = app.clone();
    let app_for_done = app.clone();
    let mut downloaded: u64 = 0;
    let mut last_total: Option<u64> = None;
    let mut last_emit = Instant::now()
        .checked_sub(PROGRESS_EMIT_INTERVAL)
        .unwrap_or_else(Instant::now);

    let bytes = update
        .download(
            move |chunk_len, content_len| {
                downloaded = downloaded.saturating_add(chunk_len as u64);
                if content_len.is_some() {
                    last_total = content_len;
                }
                if last_emit.elapsed() >= PROGRESS_EMIT_INTERVAL {
                    last_emit = Instant::now();
                    let _ = UpdateProgressEvent(UpdateProgressPayload {
                        stage: "downloading".to_owned(),
                        downloaded_bytes: downloaded,
                        total_bytes: last_total,
                    })
                    .emit(&app_for_chunk);
                }
            },
            move || {
                let _ = UpdateProgressEvent(UpdateProgressPayload {
                    stage: "verifying".to_owned(),
                    downloaded_bytes: downloaded,
                    total_bytes: last_total.or(Some(downloaded)),
                })
                .emit(&app_for_done);
            },
        )
        .await
        .map_err(|e| map_updater_error("下载并校验更新", &e))?;

    let final_len = bytes.len() as u64;
    let _ = UpdateProgressEvent(UpdateProgressPayload {
        stage: "installing".to_owned(),
        downloaded_bytes: final_len,
        total_bytes: Some(final_len),
    })
    .emit(&app);

    tracing::info!(
        version = %update.version,
        bytes = final_len,
        "更新包签名校验通过，正在准备退出并启动静默安装"
    );

    // 优雅停止本地瓦片服务与后台任务，确保 SQLite 刷盘后再由 NSIS 覆盖可执行文件
    state.local_server.stop().await;
    state.jobs.shutdown(Duration::from_secs(3)).await;

    update
        .install(&bytes)
        .map_err(|e| map_updater_error("安装更新", &e))?;

    #[cfg(not(windows))]
    app.restart();

    Ok(())
}
