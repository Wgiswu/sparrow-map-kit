//! 通用任务管理器：调度队列、状态机校验、崩溃恢复与优雅关闭。

use crate::logger::TaskLogger;
use crate::progress::ProgressReporter;
use async_trait::async_trait;
use parking_lot::Mutex;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use smk_core::{
    AppError, AppEvent, DatasetId, ErrorCode, EventSink, LogLevel, TaskId, TaskKind, TaskLog,
    TaskState, TaskStateChanged, new_id, now_ms,
};
use smk_store::{Catalog, MbtilesMode, open_mbtiles_reader};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// 可由任务引擎调度的异步作业 trait。
#[async_trait]
pub trait Job: Send + Sync + 'static {
    /// 执行作业直到完成、暂停、取消或出错。
    async fn run(&self, ctx: JobContext) -> Result<JobOutcome, AppError>;
}

/// 传给具体 [`Job`] 的运行上下文。
pub struct JobContext {
    /// 任务 ID
    pub task_id: TaskId,
    /// 取消令牌
    pub cancel: CancellationToken,
    /// 暂停信号（`true` 表示请求暂停）
    pub pause: watch::Receiver<bool>,
    /// 进度汇报器
    pub progress: ProgressReporter,
    /// 任务日志器
    pub log: TaskLogger,
    /// Catalog 句柄
    pub catalog: Catalog,
}

/// 作业执行结束结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobOutcome {
    /// 全部完成
    Completed,
    /// 完成但存在失败单元
    CompletedWithErrors,
    /// 响应暂停或鉴权保护主动暂停
    Paused {
        /// 可选暂停原因
        reason: Option<String>,
    },
    /// 响应取消
    Canceled,
}

/// 根据 `spec_json` 构建 [`Job`] 实例的工厂函数。
pub type JobFactory = Arc<dyn Fn(&str) -> Result<Arc<dyn Job>, AppError> + Send + Sync>;

/// 任务摘要（列表项）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct TaskSummary {
    /// 任务 ID
    pub id: TaskId,
    /// 任务类型
    pub kind: TaskKind,
    /// 任务名称
    pub name: String,
    /// 当前状态
    pub state: TaskState,
    /// 总单元数
    pub total: u64,
    /// 已完成数
    pub done: u64,
    /// 空瓦片数
    pub empty: u64,
    /// 失败数
    pub failed: u64,
    /// 已写入字节数
    pub bytes: u64,
    /// 创建时间（Unix ms）
    pub created_at: i64,
    /// 更新时间（Unix ms）
    pub updated_at: i64,
    /// 关联数据集 ID
    pub dataset_id: Option<DatasetId>,
}

/// 按级别划分的进度。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct ZoomProgress {
    /// 缩放级别
    pub z: u8,
    /// 总瓦片数
    pub total: u64,
    /// 已完成瓦片数
    pub done: u64,
}

/// 失败瓦片样例。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct FailedTile {
    /// 缩放级别
    pub z: u8,
    /// 列号
    pub x: u32,
    /// 行号
    pub y: u32,
    /// 尝试次数
    pub attempts: u32,
    /// 最近错误信息
    pub last_error: String,
}

/// 任务详情（用于任务详情抽屉）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct TaskDetail {
    /// 摘要信息
    pub summary: TaskSummary,
    /// 任务规格 JSON
    pub spec_json: String,
    /// 各级别进度
    pub per_zoom: Vec<ZoomProgress>,
    /// 最近 200 条日志
    pub recent_logs: Vec<TaskLog>,
    /// 最多 100 条失败瓦片样例
    pub failed_sample: Vec<FailedTile>,
}

struct RunningHandle {
    cancel: CancellationToken,
    pause_tx: watch::Sender<bool>,
    join: Option<JoinHandle<()>>,
}

struct ManagerState {
    factories: HashMap<TaskKind, JobFactory>,
    running: HashMap<TaskId, RunningHandle>,
    queue: VecDeque<TaskId>,
}

/// 通用任务调度器。
#[derive(Clone)]
pub struct JobManager {
    catalog: Catalog,
    sink: Arc<dyn EventSink>,
    max_running: watch::Receiver<u32>,
    state: Arc<Mutex<ManagerState>>,
    pump_notify: Arc<Notify>,
}

impl std::fmt::Debug for JobManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JobManager").finish_non_exhaustive()
    }
}

impl JobManager {
    /// 创建任务管理器并启动后台队列调度协程。
    #[must_use]
    pub fn new(
        catalog: Catalog,
        sink: Arc<dyn EventSink>,
        mut max_running: watch::Receiver<u32>,
    ) -> Self {
        let mgr = Self {
            catalog,
            sink,
            max_running: max_running.clone(),
            state: Arc::new(Mutex::new(ManagerState {
                factories: HashMap::new(),
                running: HashMap::new(),
                queue: VecDeque::new(),
            })),
            pump_notify: Arc::new(Notify::new()),
        };

        let mgr_pump = mgr.clone();
        tokio::spawn(async move {
            loop {
                mgr_pump.pump_queue().await;
                tokio::select! {
                    () = mgr_pump.pump_notify.notified() => {}
                    res = max_running.changed() => {
                        if res.is_err() {
                            // watch 发送端已关闭时仅靠 notify 驱动
                            loop {
                                mgr_pump.pump_notify.notified().await;
                                mgr_pump.pump_queue().await;
                            }
                        }
                    }
                }
            }
        });

        mgr
    }

    /// 注册某类任务的执行工厂。
    pub fn register(&self, kind: TaskKind, f: JobFactory) {
        self.state.lock().factories.insert(kind, f);
    }

    /// 启动恢复：把上次遗留的 `Running / Pausing / Queued` 状态全部置为 `Paused`。
    pub async fn recover(&self) -> Result<(), AppError> {
        let now = now_ms();
        let affected = self
            .catalog
            .write(move |tx| {
                let mut stmt = tx.prepare(
                    "SELECT id FROM tasks WHERE state IN ('running', 'pausing', 'queued')",
                )?;
                let ids: Vec<String> = stmt
                    .query_map([], |r| r.get(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                drop(stmt);

                if !ids.is_empty() {
                    tx.execute(
                        "UPDATE tasks SET state='paused', updated_at=?1 WHERE state IN ('running', 'pausing', 'queued')",
                        params![now],
                    )?;
                }
                Ok(ids)
            })
            .await
            .map_err(AppError::from)?;

        for id in affected {
            self.sink.emit(AppEvent::TaskState(TaskStateChanged {
                task_id: id,
                state: TaskState::Paused,
                reason: Some("程序退出导致中断".to_owned()),
            }));
        }
        Ok(())
    }

    /// 创建任务（初始状态为 `Created`）。
    pub async fn create(
        &self,
        kind: TaskKind,
        name: &str,
        spec_json: String,
    ) -> Result<TaskSummary, AppError> {
        let id = new_id();
        let now = now_ms();
        let name_owned = name.to_owned();
        let id_clone = id.clone();

        self.catalog
            .write(move |tx| {
                tx.execute(
                    "INSERT INTO tasks(id, kind, name, spec_json, state, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        id_clone,
                        kind.as_str(),
                        name_owned,
                        spec_json,
                        TaskState::Created.as_str(),
                        now,
                        now
                    ],
                )?;
                Ok(())
            })
            .await
            .map_err(AppError::from)?;

        self.get_summary(&id).await
    }

    /// 启动或恢复任务；并发槽位已满时进入 `Queued` 状态。
    pub async fn start(&self, id: &str) -> Result<TaskSummary, AppError> {
        let summary = self.get_summary(id).await?;
        if !summary.state.can_transition(TaskState::Queued)
            && !summary.state.can_transition(TaskState::Running)
        {
            return Err(AppError::new(
                ErrorCode::InvalidState,
                format!("当前状态 {:?} 不允许启动", summary.state),
            ));
        }

        let already_queued = self.state.lock().queue.iter().any(|q| q == id);
        if summary.state == TaskState::Running || already_queued {
            return Ok(summary);
        }

        self.transition_state(id, TaskState::Queued, None).await?;
        {
            let mut st = self.state.lock();
            if !st.queue.iter().any(|q| q == id) {
                st.queue.push_back(id.to_owned());
            }
        }
        self.pump_queue().await;
        self.get_summary(id).await
    }

    /// 暂停任务。
    pub async fn pause(&self, id: &str) -> Result<TaskSummary, AppError> {
        let summary = self.get_summary(id).await?;
        match summary.state {
            TaskState::Queued => {
                self.state.lock().queue.retain(|q| q != id);
                self.transition_state(id, TaskState::Paused, Some("用户暂停".to_owned()))
                    .await?;
            }
            TaskState::Running => {
                self.transition_state(id, TaskState::Pausing, None).await?;
                if let Some(handle) = self.state.lock().running.get(id) {
                    let _ = handle.pause_tx.send(true);
                }
            }
            TaskState::Pausing | TaskState::Paused => {}
            _ => {
                return Err(AppError::new(
                    ErrorCode::InvalidState,
                    format!("当前状态 {:?} 不允许暂停", summary.state),
                ));
            }
        }
        self.get_summary(id).await
    }

    /// 继续任务（等价于 `start`）。
    pub async fn resume(&self, id: &str) -> Result<TaskSummary, AppError> {
        self.start(id).await
    }

    /// 取消任务。
    pub async fn cancel(&self, id: &str) -> Result<TaskSummary, AppError> {
        let summary = self.get_summary(id).await?;
        match summary.state {
            TaskState::Created | TaskState::Queued | TaskState::Paused | TaskState::Failed => {
                self.state.lock().queue.retain(|q| q != id);
                self.transition_state(id, TaskState::Canceled, Some("用户取消".to_owned()))
                    .await?;
            }
            TaskState::Running | TaskState::Pausing => {
                if let Some(handle) = self.state.lock().running.get(id) {
                    handle.cancel.cancel();
                }
            }
            TaskState::Canceled => {}
            _ => {
                return Err(AppError::new(
                    ErrorCode::InvalidState,
                    format!("当前状态 {:?} 不允许取消", summary.state),
                ));
            }
        }
        self.get_summary(id).await
    }

    /// 删除任务；若正在运行则先取消并等待退出，可选同时删除关联数据集文件。
    pub async fn delete(&self, id: &str, delete_data: bool) -> Result<(), AppError> {
        let summary = self.get_summary(id).await?;
        self.state.lock().queue.retain(|q| q != id);

        let join_opt = {
            let mut st = self.state.lock();
            if let Some(h) = st.running.get_mut(id) {
                h.cancel.cancel();
                h.join.take()
            } else {
                None
            }
        };
        if let Some(join) = join_opt {
            let _ = tokio::time::timeout(Duration::from_secs(5), join).await;
        }

        let tid = id.to_owned();
        let ds_path: Option<String> = self
            .catalog
            .write(move |tx| {
                let mut ds_path = None;
                if delete_data && let Some(ds_id) = &summary.dataset_id {
                    let candidate_path: Option<String> = tx
                        .query_row(
                            "SELECT path FROM datasets WHERE id=?1",
                            params![ds_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    tx.execute("DELETE FROM datasets WHERE id=?1", params![ds_id])?;
                    if let Some(p) = candidate_path {
                        let still_referenced: i64 = tx.query_row(
                            "SELECT COUNT(*) FROM datasets WHERE path=?1",
                            params![p],
                            |r| r.get(0),
                        )?;
                        if still_referenced == 0 {
                            ds_path = Some(p);
                        }
                    }
                }
                tx.execute("DELETE FROM task_progress WHERE task_id=?1", params![tid])?;
                tx.execute("DELETE FROM task_logs WHERE task_id=?1", params![tid])?;
                tx.execute("DELETE FROM tasks WHERE id=?1", params![tid])?;
                Ok(ds_path)
            })
            .await
            .map_err(AppError::from)?;

        if let Some(path_str) = ds_path {
            remove_dataset_files(&PathBuf::from(path_str));
        }
        Ok(())
    }

    /// 按创建时间倒序查询任务列表。
    pub async fn list(&self, kind: Option<TaskKind>) -> Result<Vec<TaskSummary>, AppError> {
        self.catalog
            .read(move |conn| {
                let mut out = Vec::new();
                if let Some(k) = kind {
                    let mut stmt = conn.prepare(
                        "SELECT id, kind, name, state, total, done, empty, failed, bytes, created_at, updated_at, dataset_id
                         FROM tasks WHERE kind=?1 ORDER BY created_at DESC",
                    )?;
                    let rows = stmt.query_map(params![k.as_str()], row_to_summary)?;
                    for item in rows {
                        out.push(item?);
                    }
                } else {
                    let mut stmt = conn.prepare(
                        "SELECT id, kind, name, state, total, done, empty, failed, bytes, created_at, updated_at, dataset_id
                         FROM tasks ORDER BY created_at DESC",
                    )?;
                    let rows = stmt.query_map([], row_to_summary)?;
                    for item in rows {
                        out.push(item?);
                    }
                }
                Ok(out)
            })
            .await
            .map_err(AppError::from)
    }

    /// 查询单个任务详情（含各级别进度、最近 200 条日志及最多 100 条失败瓦片样例）。
    pub async fn detail(&self, id: &str) -> Result<TaskDetail, AppError> {
        let tid = id.to_owned();
        let (summary, spec_json, per_zoom, recent_logs, dataset_path) = self
            .catalog
            .read(move |conn| {
                let row: Option<(TaskSummary, String)> = conn
                    .query_row(
                        "SELECT id, kind, name, state, total, done, empty, failed, bytes, created_at, updated_at, dataset_id, spec_json
                         FROM tasks WHERE id=?1",
                        params![tid],
                        |r| {
                            let s = row_to_summary(r)?;
                            let spec: String = r.get(12)?;
                            Ok((s, spec))
                        },
                    )
                    .optional()?;

                let Some((summary, spec_json)) = row else {
                    return Err(smk_store::StoreError::App(AppError::new(
                        ErrorCode::NotFound,
                        "任务不存在",
                    )));
                };

                let mut zp_stmt = conn.prepare(
                    "SELECT z, total, done FROM task_progress WHERE task_id=?1 ORDER BY z ASC",
                )?;
                let per_zoom = zp_stmt
                    .query_map(params![summary.id], |r| {
                        Ok(ZoomProgress {
                            z: r.get(0)?,
                            total: u64::try_from(r.get::<_, i64>(1)?).unwrap_or(0),
                            done: u64::try_from(r.get::<_, i64>(2)?).unwrap_or(0),
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;

                let mut log_stmt = conn.prepare(
                    "SELECT task_id, ts, level, msg FROM task_logs WHERE task_id=?1
                     ORDER BY ts DESC, rowid DESC LIMIT 200",
                )?;
                let mut recent_logs = log_stmt
                    .query_map(params![summary.id], |r| {
                        let lvl_str: String = r.get(2)?;
                        let level = LogLevel::from_str(&lvl_str).unwrap_or(LogLevel::Info);
                        Ok(TaskLog {
                            task_id: r.get(0)?,
                            ts: r.get(1)?,
                            level,
                            msg: r.get(3)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                recent_logs.reverse();

                let dataset_path: Option<String> = if let Some(ds_id) = &summary.dataset_id {
                    conn.query_row(
                        "SELECT path FROM datasets WHERE id=?1",
                        params![ds_id],
                        |r| r.get(0),
                    )
                    .optional()?
                } else {
                    None
                };

                Ok((summary, spec_json, per_zoom, recent_logs, dataset_path))
            })
            .await
            .map_err(AppError::from)?;

        let failed_sample = if let Some(path_str) = dataset_path {
            let p = PathBuf::from(path_str);
            if p.exists() {
                tokio::task::spawn_blocking(move || {
                    open_mbtiles_reader(&p, MbtilesMode::ReadOnly)
                        .and_then(|r| r.failed(100))
                        .unwrap_or_default()
                        .into_iter()
                        .map(|f| FailedTile {
                            z: f.z,
                            x: f.x,
                            y: f.y,
                            attempts: f.attempts,
                            last_error: f.last_error,
                        })
                        .collect()
                })
                .await
                .unwrap_or_default()
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };

        Ok(TaskDetail {
            summary,
            spec_json,
            per_zoom,
            recent_logs,
            failed_sample,
        })
    }

    /// 暂停全部运行中或排队中的任务。
    pub async fn pause_all(&self) {
        let ids: Vec<String> = {
            let st = self.state.lock();
            let mut v: Vec<String> = st.queue.iter().cloned().collect();
            v.extend(st.running.keys().cloned());
            v
        };
        for id in ids {
            let _ = self.pause(&id).await;
        }
    }

    /// 继续全部处于 `Paused` 状态的任务。
    pub async fn resume_all(&self) {
        if let Ok(list) = self.list(None).await {
            for t in list {
                if t.state == TaskState::Paused {
                    let _ = self.resume(&t.id).await;
                }
            }
        }
    }

    /// 优雅关闭：暂停全部任务并等待持久化完成，超时放弃等待。
    pub async fn shutdown(&self, timeout: Duration) {
        self.pause_all().await;
        let joins: Vec<JoinHandle<()>> = {
            let mut st = self.state.lock();
            st.running
                .values_mut()
                .filter_map(|h| h.join.take())
                .collect()
        };
        let wait_all = async {
            for j in joins {
                let _ = j.await;
            }
        };
        let _ = tokio::time::timeout(timeout, wait_all).await;
    }

    /// 当前运行中的任务数（供托盘 tooltip 显示）。
    #[must_use]
    pub fn running_count(&self) -> usize {
        self.state.lock().running.len()
    }

    /// 更新任务 `spec_json`（如在调整参数或失败重试前使用）。
    pub async fn get_spec_json(&self, id: &str) -> Result<String, AppError> {
        let tid = id.to_owned();
        self.catalog
            .read(move |conn| {
                let spec: Option<String> = conn
                    .query_row(
                        "SELECT spec_json FROM tasks WHERE id=?1",
                        params![tid],
                        |r| r.get(0),
                    )
                    .optional()?;
                spec.ok_or_else(|| {
                    smk_store::StoreError::App(AppError::new(ErrorCode::NotFound, "任务不存在"))
                })
            })
            .await
            .map_err(AppError::from)
    }

    async fn get_summary(&self, id: &str) -> Result<TaskSummary, AppError> {
        let tid = id.to_owned();
        let opt = self
            .catalog
            .read(move |conn| {
                conn.query_row(
                    "SELECT id, kind, name, state, total, done, empty, failed, bytes, created_at, updated_at, dataset_id
                     FROM tasks WHERE id=?1",
                    params![tid],
                    row_to_summary,
                )
                .optional()
                .map_err(smk_store::StoreError::from)
            })
            .await
            .map_err(AppError::from)?;
        opt.ok_or_else(|| AppError::new(ErrorCode::NotFound, "任务不存在"))
    }

    async fn transition_state(
        &self,
        id: &str,
        to: TaskState,
        reason: Option<String>,
    ) -> Result<(), AppError> {
        let tid = id.to_owned();
        let now = now_ms();
        self.catalog
            .write(move |tx| {
                let cur_str: Option<String> = tx
                    .query_row("SELECT state FROM tasks WHERE id=?1", params![tid], |r| {
                        r.get(0)
                    })
                    .optional()?;
                let Some(cur_str) = cur_str else {
                    return Err(smk_store::StoreError::App(AppError::new(
                        ErrorCode::NotFound,
                        "任务不存在",
                    )));
                };
                let cur = TaskState::from_str(&cur_str)
                    .map_err(|e| smk_store::StoreError::App(AppError::internal(e)))?;
                if cur == to {
                    return Ok(());
                }
                if !cur.can_transition(to) {
                    return Err(smk_store::StoreError::App(AppError::new(
                        ErrorCode::InvalidState,
                        format!("非法状态迁移: {cur:?} -> {to:?}"),
                    )));
                }
                tx.execute(
                    "UPDATE tasks SET state=?1, updated_at=?2 WHERE id=?3",
                    params![to.as_str(), now, tid],
                )?;
                Ok(())
            })
            .await
            .map_err(AppError::from)?;

        self.sink.emit(AppEvent::TaskState(TaskStateChanged {
            task_id: id.to_owned(),
            state: to,
            reason,
        }));
        Ok(())
    }

    async fn pump_queue(&self) {
        let max_running = (*self.max_running.borrow()).max(1) as usize;

        loop {
            let next_id = {
                let mut st = self.state.lock();
                if st.running.len() >= max_running {
                    break;
                }
                st.queue.pop_front()
            };
            let Some(task_id) = next_id else {
                break;
            };

            let Ok((summary, spec_json)) = self.load_for_launch(&task_id).await else {
                continue;
            };

            let factory = {
                let st = self.state.lock();
                st.factories.get(&summary.kind).cloned()
            };

            let Some(factory) = factory else {
                let _ = self
                    .transition_state(
                        &task_id,
                        TaskState::Failed,
                        Some("未注册对应任务处理器".to_owned()),
                    )
                    .await;
                continue;
            };

            let job = match factory(&spec_json) {
                Ok(j) => j,
                Err(e) => {
                    let _ = self
                        .transition_state(&task_id, TaskState::Failed, Some(e.to_string()))
                        .await;
                    continue;
                }
            };

            if self
                .transition_state(&task_id, TaskState::Running, None)
                .await
                .is_err()
            {
                continue;
            }

            let cancel = CancellationToken::new();
            let (pause_tx, pause_rx) = watch::channel(false);
            let (progress, prog_guard) = ProgressReporter::spawn(
                task_id.clone(),
                summary.total,
                summary.done,
                summary.empty,
                summary.failed,
                summary.bytes,
                self.catalog.clone(),
                Arc::clone(&self.sink),
            );
            let (log, log_guard) = TaskLogger::spawn(
                task_id.clone(),
                self.catalog.clone(),
                Arc::clone(&self.sink),
            );

            let ctx = JobContext {
                task_id: task_id.clone(),
                cancel: cancel.clone(),
                pause: pause_rx,
                progress,
                log: log.clone(),
                catalog: self.catalog.clone(),
            };

            let mgr = self.clone();
            let tid = task_id.clone();
            let join = tokio::spawn(async move {
                let res = job.run(ctx).await;
                prog_guard.finish().await;
                log_guard.finish().await;

                match res {
                    Ok(JobOutcome::Completed) => {
                        let _ = mgr.transition_state(&tid, TaskState::Completed, None).await;
                    }
                    Ok(JobOutcome::CompletedWithErrors) => {
                        let _ = mgr
                            .transition_state(&tid, TaskState::CompletedWithErrors, None)
                            .await;
                    }
                    Ok(JobOutcome::Paused { reason }) => {
                        if mgr
                            .get_summary(&tid)
                            .await
                            .is_ok_and(|s| s.state == TaskState::Running)
                        {
                            let _ = mgr.transition_state(&tid, TaskState::Pausing, None).await;
                        }
                        let _ = mgr.transition_state(&tid, TaskState::Paused, reason).await;
                    }
                    Ok(JobOutcome::Canceled) => {
                        let _ = mgr.transition_state(&tid, TaskState::Canceled, None).await;
                    }
                    Err(e) => {
                        log.error(format!("任务失败: {e}"));
                        let _ = mgr
                            .transition_state(&tid, TaskState::Failed, Some(e.to_string()))
                            .await;
                    }
                }

                mgr.state.lock().running.remove(&tid);
                mgr.pump_notify.notify_one();
            });

            self.state.lock().running.insert(
                task_id,
                RunningHandle {
                    cancel,
                    pause_tx,
                    join: Some(join),
                },
            );
        }
    }

    async fn load_for_launch(&self, id: &str) -> Result<(TaskSummary, String), AppError> {
        let tid = id.to_owned();
        let row = self
            .catalog
            .read(move |conn| {
                conn.query_row(
                    "SELECT id, kind, name, state, total, done, empty, failed, bytes, created_at, updated_at, dataset_id, spec_json
                     FROM tasks WHERE id=?1",
                    params![tid],
                    |r| Ok((row_to_summary(r)?, r.get::<_, String>(12)?)),
                )
                .optional()
                .map_err(smk_store::StoreError::from)
            })
            .await
            .map_err(AppError::from)?;
        row.ok_or_else(|| AppError::new(ErrorCode::NotFound, "任务不存在"))
    }
}

fn row_to_summary(r: &rusqlite::Row<'_>) -> rusqlite::Result<TaskSummary> {
    let kind_str: String = r.get(1)?;
    let state_str: String = r.get(3)?;
    Ok(TaskSummary {
        id: r.get(0)?,
        kind: TaskKind::from_str(&kind_str).unwrap_or(TaskKind::Tiles),
        name: r.get(2)?,
        state: TaskState::from_str(&state_str).unwrap_or(TaskState::Created),
        total: u64::try_from(r.get::<_, i64>(4)?).unwrap_or(0),
        done: u64::try_from(r.get::<_, i64>(5)?).unwrap_or(0),
        empty: u64::try_from(r.get::<_, i64>(6)?).unwrap_or(0),
        failed: u64::try_from(r.get::<_, i64>(7)?).unwrap_or(0),
        bytes: u64::try_from(r.get::<_, i64>(8)?).unwrap_or(0),
        created_at: r.get(9)?,
        updated_at: r.get(10)?,
        dataset_id: r.get(11)?,
    })
}

fn remove_dataset_files(path: &std::path::Path) {
    if path.is_dir() {
        let _ = std::fs::remove_dir_all(path);
        return;
    }
    let _ = std::fs::remove_file(path);
    if let Some(s) = path.to_str() {
        let _ = std::fs::remove_file(format!("{s}-wal"));
        let _ = std::fs::remove_file(format!("{s}-shm"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smk_core::ChannelSink;
    use tokio::time::sleep;

    struct FakeJob {
        steps: u64,
    }

    #[async_trait]
    impl Job for FakeJob {
        async fn run(&self, mut ctx: JobContext) -> Result<JobOutcome, AppError> {
            ctx.progress.set_total(self.steps);
            ctx.progress.set_phase("downloading");
            for i in 0..self.steps {
                if ctx.cancel.is_cancelled() {
                    return Ok(JobOutcome::Canceled);
                }
                if *ctx.pause.borrow() {
                    return Ok(JobOutcome::Paused {
                        reason: Some("paused by test".to_owned()),
                    });
                }
                ctx.progress.add_done(1);
                ctx.log.info(format!("step {i}"));
                tokio::select! {
                    () = ctx.cancel.cancelled() => return Ok(JobOutcome::Canceled),
                    _ = ctx.pause.changed() => {
                        if *ctx.pause.borrow() {
                            return Ok(JobOutcome::Paused { reason: Some("paused".to_owned()) });
                        }
                    }
                    () = sleep(Duration::from_millis(20)) => {}
                }
            }
            Ok(JobOutcome::Completed)
        }
    }

    #[tokio::test]
    async fn queue_concurrency_pause_resume_and_recover() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cat = Catalog::open(&dir.path().join("catalog.sqlite")).expect("catalog");
        let (sink, mut rx) = ChannelSink::unbounded();
        let (_tx_max, rx_max) = watch::channel(1u32);

        let mgr = JobManager::new(cat.clone(), Arc::new(sink), rx_max);
        mgr.register(
            TaskKind::Tiles,
            Arc::new(|_| Ok(Arc::new(FakeJob { steps: 8 }))),
        );

        let t1 = mgr
            .create(TaskKind::Tiles, "job1", "{}".to_owned())
            .await
            .expect("create 1");
        let t2 = mgr
            .create(TaskKind::Tiles, "job2", "{}".to_owned())
            .await
            .expect("create 2");

        let s1 = mgr.start(&t1.id).await.expect("start 1");
        let s2 = mgr.start(&t2.id).await.expect("start 2");
        assert!(matches!(s1.state, TaskState::Running | TaskState::Queued));
        assert_eq!(s2.state, TaskState::Queued);

        // 等待两个任务都完成
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let l1 = mgr.detail(&t1.id).await.expect("d1").summary.state;
            let l2 = mgr.detail(&t2.id).await.expect("d2").summary.state;
            if l1 == TaskState::Completed && l2 == TaskState::Completed {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "timeout waiting completion"
            );
            sleep(Duration::from_millis(50)).await;
        }

        // 校验非法状态迁移
        let err = mgr.pause(&t1.id).await.expect_err("cannot pause completed");
        assert_eq!(err.code, ErrorCode::InvalidState);

        // 校验恢复逻辑：模拟任务运行中被强杀
        let t3 = mgr
            .create(TaskKind::Tiles, "job3", "{}".to_owned())
            .await
            .expect("create 3");
        cat.write({
            let id = t3.id.clone();
            move |tx| {
                tx.execute("UPDATE tasks SET state='running' WHERE id=?1", params![id])?;
                Ok(())
            }
        })
        .await
        .expect("force running");

        let (sink2, _rx2) = ChannelSink::unbounded();
        let (_tx2, rx_max2) = watch::channel(1u32);
        let mgr2 = JobManager::new(cat, Arc::new(sink2), rx_max2);
        mgr2.recover().await.expect("recover");
        let d3 = mgr2.detail(&t3.id).await.expect("d3");
        assert_eq!(d3.summary.state, TaskState::Paused);

        // 统计进度事件频率不超过 4 Hz
        let mut progress_count = 0usize;
        while let Ok(ev) = rx.try_recv() {
            if matches!(ev, AppEvent::TaskProgress(_)) {
                progress_count += 1;
            }
        }
        assert!(progress_count <= 40);
    }
}
