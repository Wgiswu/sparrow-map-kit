//! 跨 crate 共享的核心领域类型。

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// 任务 ID（ULID 字符串，字典序即时间序）。
pub type TaskId = String;

/// 数据集 ID（ULID 字符串）。
pub type DatasetId = String;

/// 大地坐标基准。CGCS2000 在数值上按 WGS84 处理。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Datum {
    /// WGS 84
    Wgs84,
    /// 国测局 GCJ-02（火星坐标）
    Gcj02,
    /// 百度 BD-09
    Bd09,
    /// 2000 国家大地坐标系（数值上与 WGS84 一致）
    Cgcs2000,
}

impl fmt::Display for Datum {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Self::Wgs84 => "WGS84",
            Self::Gcj02 => "GCJ02",
            Self::Bd09 => "BD09",
            Self::Cgcs2000 => "CGCS2000",
        };
        f.write_str(s)
    }
}

/// 任务类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum TaskKind {
    /// 瓦片下载
    Tiles,
    /// 数据导出
    Export,
    /// 气象下载
    Weather,
}

impl TaskKind {
    /// 数据库及显示用的小写名称。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tiles => "tiles",
            Self::Export => "export",
            Self::Weather => "weather",
        }
    }
}

impl FromStr for TaskKind {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        match s {
            "tiles" => Ok(Self::Tiles),
            "export" => Ok(Self::Export),
            "weather" => Ok(Self::Weather),
            other => Err(format!("未知任务类型: {other}")),
        }
    }
}

/// 任务生命周期状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum TaskState {
    /// 已创建，尚未入队
    Created,
    /// 排队等待执行槽位
    Queued,
    /// 运行中
    Running,
    /// 正在暂停并等待持久化
    Pausing,
    /// 已暂停
    Paused,
    /// 已完成（无失败）
    Completed,
    /// 已完成但存在部分失败单元
    CompletedWithErrors,
    /// 失败终止
    Failed,
    /// 已取消
    Canceled,
}

impl TaskState {
    /// 校验状态迁移是否合法。
    #[must_use]
    pub const fn can_transition(self, to: Self) -> bool {
        match self {
            Self::Created => matches!(to, Self::Queued | Self::Running | Self::Canceled),
            Self::Queued => matches!(to, Self::Running | Self::Paused | Self::Canceled),
            Self::Running => matches!(
                to,
                Self::Pausing
                    | Self::Completed
                    | Self::CompletedWithErrors
                    | Self::Failed
                    | Self::Canceled
            ),
            Self::Pausing => matches!(
                to,
                Self::Paused
                    | Self::Completed
                    | Self::CompletedWithErrors
                    | Self::Failed
                    | Self::Canceled
            ),
            Self::Paused | Self::Failed => {
                matches!(to, Self::Queued | Self::Running | Self::Canceled)
            }
            Self::CompletedWithErrors => matches!(to, Self::Queued | Self::Running),
            Self::Completed | Self::Canceled => false,
        }
    }

    /// 转为数据库存储字符串。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Pausing => "pausing",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::CompletedWithErrors => "completedWithErrors",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
        }
    }
}

impl FromStr for TaskState {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        match s {
            "created" => Ok(Self::Created),
            "queued" => Ok(Self::Queued),
            "running" => Ok(Self::Running),
            "pausing" => Ok(Self::Pausing),
            "paused" => Ok(Self::Paused),
            "completed" => Ok(Self::Completed),
            "completedWithErrors" => Ok(Self::CompletedWithErrors),
            "failed" => Ok(Self::Failed),
            "canceled" => Ok(Self::Canceled),
            other => Err(format!("未知任务状态: {other}")),
        }
    }
}

/// 实时任务进度载荷。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct TaskProgress {
    /// 任务 ID
    pub task_id: TaskId,
    /// 当前阶段（如 `"planning"` / `"downloading"` / `"retrying"` / `"finalizing"`）
    pub phase: String,
    /// 总单元数
    pub total: u64,
    /// 已成功完成数
    pub done: u64,
    /// 空瓦片数
    pub empty: u64,
    /// 失败数
    pub failed: u64,
    /// 已写入字节数
    pub bytes: u64,
    /// 最近 5 秒平均瓦片/秒
    pub tps: f64,
    /// 最近 5 秒平均字节/秒
    pub bps: f64,
    /// 预计剩余秒数
    pub eta_secs: Option<u64>,
    /// AIMD 当前并发
    pub concurrency: u32,
    /// 当前处理的缩放级别
    pub current_zoom: Option<u8>,
}

/// 任务状态变更事件载荷。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct TaskStateChanged {
    /// 任务 ID
    pub task_id: TaskId,
    /// 新状态
    pub state: TaskState,
    /// 可选原因说明
    pub reason: Option<String>,
}

/// 任务日志级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    /// 调试
    Debug,
    /// 信息
    Info,
    /// 警告
    Warn,
    /// 错误
    Error,
}

impl LogLevel {
    /// 转为数据库存储字符串。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Debug => "debug",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }
}

impl FromStr for LogLevel {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        match s {
            "debug" => Ok(Self::Debug),
            "info" => Ok(Self::Info),
            "warn" => Ok(Self::Warn),
            "error" => Ok(Self::Error),
            other => Err(format!("未知日志级别: {other}")),
        }
    }
}

/// 单条任务日志载荷。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct TaskLog {
    /// 任务 ID
    pub task_id: TaskId,
    /// Unix 毫秒时间戳
    pub ts: i64,
    /// 日志级别
    pub level: LogLevel,
    /// 日志内容
    pub msg: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_state_transition_matrix() {
        use TaskState::*;
        let all = [
            Created,
            Queued,
            Running,
            Pausing,
            Paused,
            Completed,
            CompletedWithErrors,
            Failed,
            Canceled,
        ];

        let expected = |from: TaskState, to: TaskState| -> bool {
            match from {
                Created => matches!(to, Queued | Running | Canceled),
                Queued => matches!(to, Running | Paused | Canceled),
                Running => matches!(
                    to,
                    Pausing | Completed | CompletedWithErrors | Failed | Canceled
                ),
                Pausing => matches!(
                    to,
                    Paused | Completed | CompletedWithErrors | Failed | Canceled
                ),
                Paused | Failed => matches!(to, Queued | Running | Canceled),
                CompletedWithErrors => matches!(to, Queued | Running),
                Completed | Canceled => false,
            }
        };

        for from in all {
            for to in all {
                assert_eq!(
                    from.can_transition(to),
                    expected(from, to),
                    "transition {from:?} -> {to:?}"
                );
            }
        }
    }
}
