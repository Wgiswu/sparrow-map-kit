//! 原子进度计数器、4 Hz 聚合采样与定时回写。

use parking_lot::Mutex;
use rusqlite::params;
use smk_core::{AppEvent, EventSink, TaskId, TaskProgress, now_ms};
use smk_store::Catalog;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::oneshot;

const SAMPLE_INTERVAL: Duration = Duration::from_millis(250);
const WINDOW_SAMPLES: usize = 20;
const DB_FLUSH_EVERY_TICKS: u32 = 20; // 20 * 250ms = 5s
const NO_ZOOM: u8 = u8::MAX;

type SnapshotKey = (u64, u64, u64, u64, u64, u32, u8, String);

#[derive(Debug)]
struct ProgressInner {
    task_id: TaskId,
    total: AtomicU64,
    done: AtomicU64,
    empty: AtomicU64,
    failed: AtomicU64,
    bytes: AtomicU64,
    concurrency: AtomicU32,
    current_zoom: AtomicU8,
    phase: Mutex<String>,
}

/// 供 `Job` 实时更新的线程安全进度汇报器。
#[derive(Clone, Debug)]
pub struct ProgressReporter {
    inner: Arc<ProgressInner>,
}

impl ProgressReporter {
    /// 创建进度汇报器并启动后台采样任务，返回 `(ProgressReporter, ProgressGuard)`。
    #[must_use]
    pub fn spawn(
        task_id: TaskId,
        initial_total: u64,
        initial_done: u64,
        initial_empty: u64,
        initial_failed: u64,
        initial_bytes: u64,
        catalog: Catalog,
        sink: Arc<dyn EventSink>,
    ) -> (Self, ProgressGuard) {
        let inner = Arc::new(ProgressInner {
            task_id,
            total: AtomicU64::new(initial_total),
            done: AtomicU64::new(initial_done),
            empty: AtomicU64::new(initial_empty),
            failed: AtomicU64::new(initial_failed),
            bytes: AtomicU64::new(initial_bytes),
            concurrency: AtomicU32::new(0),
            current_zoom: AtomicU8::new(NO_ZOOM),
            phase: Mutex::new("planning".to_owned()),
        });

        let (stop_tx, mut stop_rx) = oneshot::channel::<()>();
        let worker_inner = Arc::clone(&inner);
        let handle = tokio::spawn(async move {
            let mut interval = tokio::time::interval(SAMPLE_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

            let mut history: VecDeque<(u64, u64)> = VecDeque::with_capacity(WINDOW_SAMPLES + 1);
            let mut last_snapshot: Option<SnapshotKey> = None;
            let mut tick_count = 0u32;

            loop {
                tokio::select! {
                    biased;
                    _ = &mut stop_rx => {
                        flush_counters(&worker_inner, &catalog).await;
                        emit_snapshot(&worker_inner, &mut history, &sink, &mut last_snapshot, true);
                        break;
                    }
                    _ = interval.tick() => {
                        tick_count = tick_count.wrapping_add(1);
                        emit_snapshot(&worker_inner, &mut history, &sink, &mut last_snapshot, false);
                        if tick_count.is_multiple_of(DB_FLUSH_EVERY_TICKS) {
                            flush_counters(&worker_inner, &catalog).await;
                        }
                    }
                }
            }
        });

        (
            Self { inner },
            ProgressGuard {
                stop_tx: Some(stop_tx),
                handle: Some(handle),
            },
        )
    }

    /// 仅在单元测试中使用的独立汇报器（不连接后台持久化循环）。
    #[must_use]
    pub fn standalone(task_id: TaskId) -> Self {
        Self {
            inner: Arc::new(ProgressInner {
                task_id,
                total: AtomicU64::new(0),
                done: AtomicU64::new(0),
                empty: AtomicU64::new(0),
                failed: AtomicU64::new(0),
                bytes: AtomicU64::new(0),
                concurrency: AtomicU32::new(0),
                current_zoom: AtomicU8::new(NO_ZOOM),
                phase: Mutex::new("planning".to_owned()),
            }),
        }
    }

    /// 设置总单元数。
    pub fn set_total(&self, v: u64) {
        self.inner.total.store(v, Ordering::Relaxed);
    }

    /// 设置已完成数。
    pub fn set_done(&self, v: u64) {
        self.inner.done.store(v, Ordering::Relaxed);
    }

    /// 累加已完成数。
    pub fn add_done(&self, delta: u64) {
        self.inner.done.fetch_add(delta, Ordering::Relaxed);
    }

    /// 设置空瓦片数。
    pub fn set_empty(&self, v: u64) {
        self.inner.empty.store(v, Ordering::Relaxed);
    }

    /// 累加空瓦片数。
    pub fn add_empty(&self, delta: u64) {
        self.inner.empty.fetch_add(delta, Ordering::Relaxed);
    }

    /// 设置失败数。
    pub fn set_failed(&self, v: u64) {
        self.inner.failed.store(v, Ordering::Relaxed);
    }

    /// 累加失败数。
    pub fn add_failed(&self, delta: u64) {
        self.inner.failed.fetch_add(delta, Ordering::Relaxed);
    }

    /// 累加已写入字节数。
    pub fn add_bytes(&self, delta: u64) {
        self.inner.bytes.fetch_add(delta, Ordering::Relaxed);
    }

    /// 设置已写入字节数。
    pub fn set_bytes(&self, v: u64) {
        self.inner.bytes.store(v, Ordering::Relaxed);
    }

    /// 设置当前 AIMD 并发度。
    pub fn set_concurrency(&self, c: u32) {
        self.inner.concurrency.store(c, Ordering::Relaxed);
    }

    /// 设置当前缩放级别。
    pub fn set_current_zoom(&self, z: Option<u8>) {
        self.inner
            .current_zoom
            .store(z.unwrap_or(NO_ZOOM), Ordering::Relaxed);
    }

    /// 设置当前阶段描述。
    pub fn set_phase(&self, phase: impl Into<String>) {
        *self.inner.phase.lock() = phase.into();
    }

    /// 读取当前计数快照 `(total, done, empty, failed, bytes)`。
    #[must_use]
    pub fn counts(&self) -> (u64, u64, u64, u64, u64) {
        (
            self.inner.total.load(Ordering::Relaxed),
            self.inner.done.load(Ordering::Relaxed),
            self.inner.empty.load(Ordering::Relaxed),
            self.inner.failed.load(Ordering::Relaxed),
            self.inner.bytes.load(Ordering::Relaxed),
        )
    }
}

/// 确保后台进度采样循环在任务结束时执行最终落盘的守卫。
pub struct ProgressGuard {
    stop_tx: Option<oneshot::Sender<()>>,
    handle: Option<tokio::task::JoinHandle<()>>,
}

impl ProgressGuard {
    /// 停止后台采样并等待最终落盘完成。
    pub async fn finish(mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
        if let Some(h) = self.handle.take() {
            let _ = h.await;
        }
    }
}

impl Drop for ProgressGuard {
    fn drop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
    }
}

fn emit_snapshot(
    inner: &ProgressInner,
    history: &mut VecDeque<(u64, u64)>,
    sink: &Arc<dyn EventSink>,
    last_snapshot: &mut Option<SnapshotKey>,
    force: bool,
) {
    let total = inner.total.load(Ordering::Relaxed);
    let done = inner.done.load(Ordering::Relaxed);
    let empty = inner.empty.load(Ordering::Relaxed);
    let failed = inner.failed.load(Ordering::Relaxed);
    let bytes = inner.bytes.load(Ordering::Relaxed);
    let concurrency = inner.concurrency.load(Ordering::Relaxed);
    let zoom_raw = inner.current_zoom.load(Ordering::Relaxed);
    let phase = inner.phase.lock().clone();

    let processed = done.saturating_add(empty);
    if history.len() > WINDOW_SAMPLES {
        history.pop_front();
    }
    history.push_back((processed, bytes));

    let cur_key = (
        total,
        done,
        empty,
        failed,
        bytes,
        concurrency,
        zoom_raw,
        phase.clone(),
    );
    if !force && last_snapshot.as_ref() == Some(&cur_key) {
        return;
    }
    *last_snapshot = Some(cur_key);

    let (tps, bps) = if history.len() >= 2 {
        let first = history.front().copied().unwrap_or((processed, bytes));
        let last = history.back().copied().unwrap_or((processed, bytes));
        let dt = ((history.len() - 1) as f64) * SAMPLE_INTERVAL.as_secs_f64();
        if dt > 0.0 {
            let d_tiles = last.0.saturating_sub(first.0) as f64;
            let d_bytes = last.1.saturating_sub(first.1) as f64;
            (d_tiles / dt, d_bytes / dt)
        } else {
            (0.0, 0.0)
        }
    } else {
        (0.0, 0.0)
    };

    let remaining = total.saturating_sub(done.saturating_add(failed));
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let eta_secs = if tps > 0.01 && remaining > 0 {
        Some(((remaining as f64) / tps).ceil() as u64)
    } else if remaining == 0 && total > 0 {
        Some(0)
    } else {
        None
    };

    sink.emit(AppEvent::TaskProgress(TaskProgress {
        task_id: inner.task_id.clone(),
        phase,
        total,
        done,
        empty,
        failed,
        bytes,
        tps,
        bps,
        eta_secs,
        concurrency,
        current_zoom: if zoom_raw == NO_ZOOM {
            None
        } else {
            Some(zoom_raw)
        },
    }));
}

async fn flush_counters(inner: &ProgressInner, catalog: &Catalog) {
    let task_id = inner.task_id.clone();
    let total = i64::try_from(inner.total.load(Ordering::Relaxed)).unwrap_or(i64::MAX);
    let done = i64::try_from(inner.done.load(Ordering::Relaxed)).unwrap_or(i64::MAX);
    let empty = i64::try_from(inner.empty.load(Ordering::Relaxed)).unwrap_or(i64::MAX);
    let failed = i64::try_from(inner.failed.load(Ordering::Relaxed)).unwrap_or(i64::MAX);
    let bytes = i64::try_from(inner.bytes.load(Ordering::Relaxed)).unwrap_or(i64::MAX);
    let updated_at = now_ms();

    let _ = catalog
        .write(move |tx| {
            tx.execute(
                "UPDATE tasks SET total=?1, done=?2, empty=?3, failed=?4, bytes=?5, updated_at=?6 WHERE id=?7",
                params![total, done, empty, failed, bytes, updated_at, task_id],
            )?;
            Ok(())
        })
        .await;
}
