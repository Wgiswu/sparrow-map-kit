//! SparrowMapKit Tauri v2 桌面应用入口库。

pub mod commands;
pub mod events;
pub mod logging;
pub mod protocol;
pub mod state;
pub mod tray;
pub mod window_sizing;

use arc_swap::ArcSwap;
use events::{
    TaskLogEvent, TaskProgressEvent, TaskStateEvent, TauriEventSink, UpdateProgressEvent,
};
use parking_lot::Mutex;
use smk_jobs::JobManager;
use smk_net::{DomainGuard, HttpPool};
use smk_serve::{LocalTileServer, build_default_router_with_readers};
use smk_store::{Catalog, load_or_init_paths};
use smk_tiles::{
    CredStore, EstimateCache, ExportDeps, SourceRegistry, TileDeps, register_export_job,
    register_tile_job,
};
use state::AppState;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::time::Duration;
use sysinfo::{Networks, System};
use tauri::{Emitter, Manager, RunEvent, WindowEvent};
use tokio::sync::watch;

/// 注意前端命令名按附录 D 暴露为 `cover_estimate`：为 `cover_estimate_cmd` 加 `#[tauri::command(rename = "cover_estimate")]`？
/// `tauri-specta` 支持通过函数名导出，因此用 `#[allow(non_snake_case)]` 或直接命名；此处统一使用 `cover_estimate`。
#[tauri::command]
#[specta::specta]
async fn cover_estimate(
    state: tauri::State<'_, AppState>,
    source_id: String,
    area: smk_geo::AreaSpec,
    zooms: Vec<u8>,
    sample: bool,
) -> Result<smk_tiles::EstimateResult, smk_core::AppError> {
    commands::tasks::cover_estimate_cmd(state, source_id, area, zooms, sample).await
}

/// 启动 Tauri 应用。
pub fn run() {
    let paths = load_or_init_paths(None).expect("初始化工作区路径失败");
    let catalog = Catalog::open(&paths.catalog_db).expect("打开 catalog.sqlite 失败");
    let initial_settings =
        tauri::async_runtime::block_on(catalog.load_settings()).expect("读取应用设置失败");

    let log_guard = logging::init_logging(&paths.logs_dir, initial_settings.log.level);
    tracing::info!("startup: process_start");

    let settings_arc = Arc::new(initial_settings.clone());
    let (settings_tx, settings_rx) = watch::channel(Arc::clone(&settings_arc));
    let (max_running_tx, max_running_rx) =
        watch::channel(initial_settings.download.max_running_tasks);

    let creds = CredStore::system();
    let rt_handle = tauri::async_runtime::handle();
    let (http, sources, router, readers) = rt_handle.block_on(async {
        let http = HttpPool::new(settings_rx.clone()).expect("初始化 HTTP 连接池失败");
        let sources = SourceRegistry::load(catalog.clone())
            .await
            .expect("加载图源注册表失败");
        let (router, readers) = build_default_router_with_readers(
            catalog.clone(),
            sources.clone(),
            creds.clone(),
            http.clone(),
            settings_rx.clone(),
        );
        (http, sources, router, readers)
    });

    let local_server = LocalTileServer::new(catalog.clone(), readers.clone());
    let auto_start_server = initial_settings.server.auto_start;
    let initial_server_port = initial_settings.server.port;
    let initial_server_lan = initial_settings.server.lan;
    let estimate_cache = EstimateCache::new();
    let proto_router = router.clone();

    let specta = build_specta_builder();

    #[cfg(debug_assertions)]
    export_specta_bindings(&specta);

    let builder = tauri::Builder::default()
        // single-instance 必须第一个注册
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            tray::show_main_window(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_os::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .register_asynchronous_uri_scheme_protocol("smk", move |_ctx, request, responder| {
            protocol::handle_protocol_request(proto_router.clone(), request, responder);
        })
        .invoke_handler(specta.invoke_handler())
        .setup(move |app| {
            specta.mount_events(app);
            tray::setup_tray(app.handle())?;

            let running_counter = Arc::new(AtomicUsize::new(0));
            let sink: Arc<dyn smk_core::EventSink> = Arc::new(TauriEventSink::new(
                app.handle().clone(),
                running_counter,
                tray::TRAY_ID,
            ));

            let jobs = tauri::async_runtime::block_on(async {
                let jobs = JobManager::new(catalog.clone(), sink, max_running_rx);
                let guard = DomainGuard::new();
                register_tile_job(
                    &jobs,
                    TileDeps {
                        http: http.clone(),
                        sources: sources.clone(),
                        creds: creds.clone(),
                        workspace: paths.workspace_dir.clone(),
                        settings: settings_rx.clone(),
                        guard,
                    },
                );
                register_export_job(
                    &jobs,
                    ExportDeps {
                        settings: settings_rx.clone(),
                    },
                );
                jobs.recover().await?;
                Ok::<_, smk_core::AppError>(jobs)
            })?;

            if auto_start_server {
                let srv = local_server.clone();
                tauri::async_runtime::spawn(async move {
                    match srv.start(initial_server_port, initial_server_lan).await {
                        Ok(st) => {
                            tracing::info!(
                                url = ?st.local_url,
                                lan = st.lan,
                                "本地 HTTP 瓦片服务已随应用自动启动"
                            );
                        }
                        Err(e) => {
                            tracing::warn!(error = %e, "本地 HTTP 瓦片服务自动启动失败");
                        }
                    }
                });
            }

            let state = AppState {
                catalog,
                settings: ArcSwap::new(settings_arc),
                settings_tx,
                max_running_tx,
                paths,
                http,
                sources,
                creds,
                jobs,
                estimate_cache,
                router,
                readers,
                local_server,
                sys: Mutex::new((System::new(), Networks::new_with_refreshed_list())),
                log_guard: Mutex::new(log_guard),
                pending_update: tokio::sync::Mutex::new(None),
                update_in_progress: AtomicBool::new(false),
            };
            app.manage(state);

            if let Some(main_win) = app.get_webview_window("main") {
                window_sizing::apply_adaptive_window_size(&main_win);

                let app_handle = app.handle().clone();
                main_win.on_window_event(move |event| {
                    if let WindowEvent::CloseRequested { api, .. } = event {
                        let st = app_handle.state::<AppState>();
                        let cur = st.settings.load_full();
                        if cur.ui.close_to_tray {
                            api.prevent_close();
                            if let Some(w) = app_handle.get_webview_window("main") {
                                let _ = w.hide();
                            }
                            if !cur.ui.tray_hint_shown {
                                let _ = app_handle.emit("smk://tray-hint", ());
                                let handle_c = app_handle.clone();
                                tauri::async_runtime::spawn(async move {
                                    let st = handle_c.state::<AppState>();
                                    if let Ok(updated) = st
                                        .catalog
                                        .patch_settings(serde_json::json!({
                                            "ui": { "trayHintShown": true }
                                        }))
                                        .await
                                    {
                                        let arc = Arc::new(updated);
                                        st.settings.store(Arc::clone(&arc));
                                        let _ = st.settings_tx.send(arc);
                                    }
                                });
                            }
                        }
                    }
                });
            }

            Ok(())
        });

    let app = builder
        .build(tauri::generate_context!())
        .expect("构建 Tauri 应用失败");

    app.run(|app_handle, event| {
        if let RunEvent::ExitRequested { .. } = event
            && let Some(st) = app_handle.try_state::<AppState>()
        {
            tauri::async_runtime::block_on(async {
                st.local_server.stop().await;
                st.jobs.shutdown(Duration::from_secs(5)).await;
            });
        }
    });
}

fn build_specta_builder() -> tauri_specta::Builder<tauri::Wry> {
    tauri_specta::Builder::<tauri::Wry>::new()
        .commands(tauri_specta::collect_commands![
            commands::system::app_info,
            commands::system::system_stats,
            commands::system::log_frontend,
            commands::system::open_path,
            commands::settings::settings_get,
            commands::settings::settings_set,
            commands::settings::workspace_set,
            commands::sources::sources_list,
            commands::sources::source_get_toml,
            commands::sources::source_upsert,
            commands::sources::source_delete,
            commands::sources::source_set_enabled,
            commands::sources::source_set_favorite,
            commands::sources::source_test,
            commands::area::area_import,
            commands::area::area_validate,
            commands::area::region_children,
            commands::area::region_boundary,
            cover_estimate,
            commands::tasks::task_create_tiles,
            commands::tasks::task_start,
            commands::tasks::task_pause,
            commands::tasks::task_resume,
            commands::tasks::task_cancel,
            commands::tasks::task_delete,
            commands::tasks::task_list,
            commands::tasks::task_detail,
            commands::tasks::task_retry_failed,
            commands::datasets::dataset_list,
            commands::datasets::dataset_info,
            commands::datasets::dataset_tile_zooms,
            commands::datasets::dataset_import_mbtiles,
            commands::datasets::dataset_preview_dir,
            commands::datasets::dataset_import_dir,
            commands::datasets::dataset_import_terrain,
            commands::datasets::dataset_delete,
            commands::server::server_start,
            commands::server::server_stop,
            commands::server::server_status,
            commands::export::export_mosaic_check,
            commands::export::export_mosaic_create,
            commands::export::export_terrain_check,
            commands::export::export_terrain_create,
            commands::credentials::credential_set,
            commands::credentials::credential_status,
            commands::credentials::credential_delete,
            commands::net::proxy_test,
            commands::updater::update_check,
            commands::updater::update_download_and_install,
        ])
        .events(tauri_specta::collect_events![
            TaskProgressEvent,
            TaskStateEvent,
            TaskLogEvent,
            UpdateProgressEvent
        ])
}

#[cfg(any(debug_assertions, test))]
fn export_specta_bindings(specta: &tauri_specta::Builder<tauri::Wry>) {
    specta
        .export(
            specta_typescript::Typescript::default()
                .bigint(specta_typescript::BigIntExportBehavior::Number)
                .header("// @ts-nocheck\n"),
            "../src/bindings.ts",
        )
        .expect("export typescript bindings");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_typescript_bindings() {
        let specta = build_specta_builder();
        export_specta_bindings(&specta);
    }
}
