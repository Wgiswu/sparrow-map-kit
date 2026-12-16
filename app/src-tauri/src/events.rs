//! Tauri 事件定义与 `EventSink` 桥接实现。

use parking_lot::Mutex;
use serde::Serialize;
use smk_core::{
    AppEvent, EventSink, LogLevel, TaskLog, TaskProgress, TaskState, TaskStateChanged, now_ms,
};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tauri::AppHandle;
use tauri_specta::Event;

const MAX_LOG_EVENTS_PER_SEC: u32 = 20;

/// 任务进度更新事件。
#[derive(Debug, Clone, Serialize, specta::Type, tauri_specta::Event)]
pub struct TaskProgressEvent(pub TaskProgress);

/// 任务状态变更事件。
#[derive(Debug, Clone, Serialize, specta::Type, tauri_specta::Event)]
pub struct TaskStateEvent(pub TaskStateChanged);

/// 任务日志事件。
#[derive(Debug, Clone, Serialize, specta::Type, tauri_specta::Event)]
pub struct TaskLogEvent(pub TaskLog);

/// 在线更新下载与安装进度载荷。
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgressPayload {
    /// 阶段：`downloading` / `verifying` / `installing`
    pub stage: String,
    /// 已下载字节数
    pub downloaded_bytes: u64,
    /// 总字节数（未知时为 `None`）
    pub total_bytes: Option<u64>,
}

/// 在线更新进度事件。
#[derive(Debug, Clone, Serialize, specta::Type, tauri_specta::Event)]
pub struct UpdateProgressEvent(pub UpdateProgressPayload);

struct LogRateBucket {
    window_start: Instant,
    sent: u32,
    dropped: u32,
}

/// 将 `smk-core` 事件转发给 Tauri 前端窗口并同步更新托盘提示。
pub struct TauriEventSink {
    app: AppHandle,
    log_buckets: Mutex<HashMap<String, LogRateBucket>>,
    running_tasks: Arc<AtomicUsize>,
    tray_id: &'static str,
}

impl TauriEventSink {
    /// 构建事件桥接器。
    #[must_use]
    pub fn new(app: AppHandle, running_tasks: Arc<AtomicUsize>, tray_id: &'static str) -> Self {
        Self {
            app,
            log_buckets: Mutex::new(HashMap::new()),
            running_tasks,
            tray_id,
        }
    }

    fn update_tray_tooltip(&self, state: TaskState) {
        let count = match state {
            TaskState::Running => self.running_tasks.fetch_add(1, Ordering::Relaxed) + 1,
            TaskState::Paused
            | TaskState::Completed
            | TaskState::CompletedWithErrors
            | TaskState::Failed
            | TaskState::Canceled => {
                let prev = self.running_tasks.load(Ordering::Relaxed);
                let next = prev.saturating_sub(1);
                self.running_tasks.store(next, Ordering::Relaxed);
                next
            }
            _ => self.running_tasks.load(Ordering::Relaxed),
        };
        if let Some(tray) = self.app.tray_by_id(self.tray_id) {
            let tip = if count > 0 {
                format!("麻雀地图工具箱 · {count} 个任务进行中")
            } else {
                "麻雀地图工具箱".to_owned()
            };
            let _ = tray.set_tooltip(Some(&tip));
        }
    }
}

impl EventSink for TauriEventSink {
    fn emit(&self, ev: AppEvent) {
        match ev {
            AppEvent::TaskProgress(p) => {
                let _ = TaskProgressEvent(p).emit(&self.app);
            }
            AppEvent::TaskState(s) => {
                self.update_tray_tooltip(s.state);
                let _ = TaskStateEvent(s).emit(&self.app);
            }
            AppEvent::TaskLog(l) => {
                let mut emit_list = Vec::new();
                {
                    let mut map = self.log_buckets.lock();
                    let bucket = map
                        .entry(l.task_id.clone())
                        .or_insert_with(|| LogRateBucket {
                            window_start: Instant::now(),
                            sent: 0,
                            dropped: 0,
                        });
                    if bucket.window_start.elapsed() >= Duration::from_secs(1) {
                        if bucket.dropped > 0 {
                            emit_list.push(TaskLog {
                                task_id: l.task_id.clone(),
                                ts: now_ms(),
                                level: LogLevel::Warn,
                                msg: format!("已省略 {} 条日志", bucket.dropped),
                            });
                        }
                        bucket.window_start = Instant::now();
                        bucket.sent = 0;
                        bucket.dropped = 0;
                    }
                    if bucket.sent < MAX_LOG_EVENTS_PER_SEC {
                        bucket.sent += 1;
                        emit_list.push(l);
                    } else {
                        bucket.dropped += 1;
                    }
                }
                for item in emit_list {
                    let _ = TaskLogEvent(item).emit(&self.app);
                }
            }
        }
    }
}
