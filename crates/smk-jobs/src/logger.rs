//! 任务日志记录器：同时写入 tracing、限流转发事件并批量持久化到 `task_logs`。

use rusqlite::params;
use smk_core::{AppEvent, EventSink, LogLevel, TaskId, TaskLog, now_ms};
use smk_store::Catalog;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};

const MAX_LOGS_PER_TASK: i64 = 5000;
const MAX_EVENTS_PER_SEC: u32 = 20;

/// 异步批量写入 `task_logs` 的任务日志器。
#[derive(Clone, Debug)]
pub struct TaskLogger {
    task_id: TaskId,
    tx: mpsc::UnboundedSender<LogCmd>,
}

enum LogCmd {
    Entry(TaskLog),
    Flush(oneshot::Sender<()>),
}

/// 确保任务退出前日志刷盘完成。
pub struct LoggerGuard {
    tx: mpsc::UnboundedSender<LogCmd>,
    handle: Option<tokio::task::JoinHandle<()>>,
}

impl LoggerGuard {
    /// 刷新并等待日志写入协程退出。
    pub async fn finish(mut self) {
        let (ack_tx, ack_rx) = oneshot::channel();
        let _ = self.tx.send(LogCmd::Flush(ack_tx));
        let _ = ack_rx.await;
        if let Some(h) = self.handle.take() {
            h.abort();
        }
    }
}

impl TaskLogger {
    /// 创建任务日志器并启动 1 秒批写入协程。
    #[must_use]
    pub fn spawn(
        task_id: TaskId,
        catalog: Catalog,
        sink: Arc<dyn EventSink>,
    ) -> (Self, LoggerGuard) {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let worker_tx = tx.clone();
        let tid = task_id.clone();

        let handle = tokio::spawn(async move {
            let mut buf: Vec<TaskLog> = Vec::new();
            let mut interval = tokio::time::interval(Duration::from_secs(1));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

            let mut window_start = Instant::now();
            let mut emitted_in_window = 0u32;
            let mut dropped_in_window = 0u32;

            loop {
                tokio::select! {
                    biased;
                    cmd = rx.recv() => match cmd {
                        Some(LogCmd::Entry(entry)) => {
                            if window_start.elapsed() >= Duration::from_secs(1) {
                                if dropped_in_window > 0 {
                                    sink.emit(AppEvent::TaskLog(TaskLog {
                                        task_id: tid.clone(),
                                        ts: now_ms(),
                                        level: LogLevel::Warn,
                                        msg: format!("已省略 {dropped_in_window} 条日志"),
                                    }));
                                }
                                window_start = Instant::now();
                                emitted_in_window = 0;
                                dropped_in_window = 0;
                            }
                            if emitted_in_window < MAX_EVENTS_PER_SEC {
                                emitted_in_window += 1;
                                sink.emit(AppEvent::TaskLog(entry.clone()));
                            } else {
                                dropped_in_window += 1;
                            }
                            buf.push(entry);
                        }
                        Some(LogCmd::Flush(ack)) => {
                            if dropped_in_window > 0 {
                                sink.emit(AppEvent::TaskLog(TaskLog {
                                    task_id: tid.clone(),
                                    ts: now_ms(),
                                    level: LogLevel::Warn,
                                    msg: format!("已省略 {dropped_in_window} 条日志"),
                                }));
                            }
                            flush_logs(&catalog, &tid, &mut buf).await;
                            let _ = ack.send(());
                            break;
                        }
                        None => {
                            flush_logs(&catalog, &tid, &mut buf).await;
                            break;
                        }
                    },
                    _ = interval.tick() => {
                        if dropped_in_window > 0 && window_start.elapsed() >= Duration::from_secs(1) {
                            sink.emit(AppEvent::TaskLog(TaskLog {
                                task_id: tid.clone(),
                                ts: now_ms(),
                                level: LogLevel::Warn,
                                msg: format!("已省略 {dropped_in_window} 条日志"),
                            }));
                            window_start = Instant::now();
                            emitted_in_window = 0;
                            dropped_in_window = 0;
                        }
                        if !buf.is_empty() {
                            flush_logs(&catalog, &tid, &mut buf).await;
                        }
                    }
                }
            }
        });

        (
            Self { task_id, tx },
            LoggerGuard {
                tx: worker_tx,
                handle: Some(handle),
            },
        )
    }

    /// 构造单元测试用的空日志器。
    #[must_use]
    pub fn standalone(task_id: TaskId) -> Self {
        let (tx, _rx) = mpsc::unbounded_channel();
        Self { task_id, tx }
    }

    /// 记录调试日志。
    pub fn debug(&self, msg: impl Into<String>) {
        let msg = msg.into();
        tracing::debug!(task_id = %self.task_id, "{msg}");
        let _ = self.tx.send(LogCmd::Entry(TaskLog {
            task_id: self.task_id.clone(),
            ts: now_ms(),
            level: LogLevel::Debug,
            msg,
        }));
    }

    /// 记录信息日志。
    pub fn info(&self, msg: impl Into<String>) {
        let msg = msg.into();
        tracing::info!(task_id = %self.task_id, "{msg}");
        let _ = self.tx.send(LogCmd::Entry(TaskLog {
            task_id: self.task_id.clone(),
            ts: now_ms(),
            level: LogLevel::Info,
            msg,
        }));
    }

    /// 记录警告日志。
    pub fn warn(&self, msg: impl Into<String>) {
        let msg = msg.into();
        tracing::warn!(task_id = %self.task_id, "{msg}");
        let _ = self.tx.send(LogCmd::Entry(TaskLog {
            task_id: self.task_id.clone(),
            ts: now_ms(),
            level: LogLevel::Warn,
            msg,
        }));
    }

    /// 记录错误日志。
    pub fn error(&self, msg: impl Into<String>) {
        let msg = msg.into();
        tracing::error!(task_id = %self.task_id, "{msg}");
        let _ = self.tx.send(LogCmd::Entry(TaskLog {
            task_id: self.task_id.clone(),
            ts: now_ms(),
            level: LogLevel::Error,
            msg,
        }));
    }
}

async fn flush_logs(catalog: &Catalog, task_id: &str, buf: &mut Vec<TaskLog>) {
    if buf.is_empty() {
        return;
    }
    let entries = std::mem::take(buf);
    let tid = task_id.to_owned();
    let _ = catalog
        .write(move |tx| {
            {
                let mut stmt = tx.prepare_cached(
                    "INSERT INTO task_logs(task_id, ts, level, msg) VALUES (?1, ?2, ?3, ?4)",
                )?;
                for e in &entries {
                    stmt.execute(params![e.task_id, e.ts, e.level.as_str(), e.msg])?;
                }
            }
            // 保留最近 5000 条
            tx.execute(
                "DELETE FROM task_logs WHERE task_id=?1 AND rowid NOT IN (
                    SELECT rowid FROM task_logs WHERE task_id=?1 ORDER BY ts DESC, rowid DESC LIMIT ?2
                )",
                params![tid, MAX_LOGS_PER_TASK],
            )?;
            Ok(())
        })
        .await;
}
