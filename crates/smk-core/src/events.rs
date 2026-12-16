//! 事件抽象与测试用 Sink 实现。

use crate::types::{TaskLog, TaskProgress, TaskStateChanged};
use tokio::sync::mpsc;

/// 核心层向 UI 或 CLI 发出的统一事件枚举。
#[derive(Debug, Clone)]
pub enum AppEvent {
    /// 任务进度更新
    TaskProgress(TaskProgress),
    /// 任务状态变更
    TaskState(TaskStateChanged),
    /// 任务日志
    TaskLog(TaskLog),
}

/// 核心 crate 与 UI 解耦的事件接收器。
pub trait EventSink: Send + Sync + 'static {
    /// 发送一条应用事件。
    fn emit(&self, ev: AppEvent);
}

/// 丢弃所有事件的空接收器（用于不需要实时事件输出的场景）。
#[derive(Debug, Default, Clone, Copy)]
pub struct NullSink;

impl EventSink for NullSink {
    fn emit(&self, _ev: AppEvent) {}
}

/// 将事件转发到 `tokio::sync::mpsc::UnboundedSender` 的接收器（主要用于测试）。
#[derive(Debug, Clone)]
pub struct ChannelSink {
    tx: mpsc::UnboundedSender<AppEvent>,
}

impl ChannelSink {
    /// 创建一对 `(ChannelSink, UnboundedReceiver<AppEvent>)`。
    #[must_use]
    pub fn unbounded() -> (Self, mpsc::UnboundedReceiver<AppEvent>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (Self { tx }, rx)
    }
}

impl EventSink for ChannelSink {
    fn emit(&self, ev: AppEvent) {
        let _ = self.tx.send(ev);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{TaskState, TaskStateChanged};

    #[test]
    fn channel_sink_forwards_events() {
        let (sink, mut rx) = ChannelSink::unbounded();
        sink.emit(AppEvent::TaskState(TaskStateChanged {
            task_id: "t1".to_owned(),
            state: TaskState::Running,
            reason: None,
        }));
        let recv = rx.try_recv().expect("event received");
        assert!(matches!(recv, AppEvent::TaskState(s) if s.task_id == "t1"));
    }

    #[test]
    fn null_sink_ignores_events() {
        let sink = NullSink;
        sink.emit(AppEvent::TaskState(TaskStateChanged {
            task_id: "t1".to_owned(),
            state: TaskState::Canceled,
            reason: None,
        }));
    }
}
