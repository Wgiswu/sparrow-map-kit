//! 全局应用状态容器。

use arc_swap::ArcSwap;
use parking_lot::Mutex;
use smk_core::Settings;
use smk_jobs::JobManager;
use smk_net::HttpPool;
use smk_serve::{LocalTileServer, ProtocolRouter, TileReaders};
use smk_store::{AppPaths, Catalog};
use smk_tiles::{CredStore, EstimateCache, SourceRegistry};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use sysinfo::{Networks, System};
use tauri_plugin_updater::Update;
use tokio::sync::{Mutex as AsyncMutex, watch};
use tracing_appender::non_blocking::WorkerGuard;

/// Tauri 托管的共享应用状态。
pub struct AppState {
    /// Catalog 数据库连接句柄
    pub catalog: Catalog,
    /// 全局设置（热更新快照）
    pub settings: ArcSwap<Settings>,
    /// 设置变更通知发送端
    pub settings_tx: watch::Sender<Arc<Settings>>,
    /// 同时运行任务数变更通知发送端
    pub max_running_tx: watch::Sender<u32>,
    /// 工作区与日志路径
    pub paths: AppPaths,
    /// HTTP 连接池
    pub http: HttpPool,
    /// 图源注册表
    pub sources: SourceRegistry,
    /// 凭据管理
    pub creds: CredStore,
    /// 任务调度引擎
    pub jobs: JobManager,
    /// 估算缓存
    pub estimate_cache: EstimateCache,
    /// 自定义协议路由器
    pub router: ProtocolRouter,
    /// 数据集共享读取池（`smk://` 与本地 HTTP 服务复用）
    pub readers: TileReaders,
    /// 本地 HTTP 瓦片服务（XYZ / TileJSON / WMTS）
    pub local_server: LocalTileServer,
    /// 系统指标采集器
    pub sys: Mutex<(System, Networks)>,
    /// 非阻塞日志后台线程守卫
    pub log_guard: Mutex<Option<WorkerGuard>>,
    /// 最近一次检查到的待安装更新对象
    pub pending_update: AsyncMutex<Option<Update>>,
    /// 防止并发重复触发更新下载与安装
    pub update_in_progress: AtomicBool,
}
