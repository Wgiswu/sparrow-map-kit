//! 公共领域类型、错误码、事件总线、凭据脱敏与设置结构。

pub mod error;
pub mod events;
pub mod id;
pub mod redact;
pub mod settings;
pub mod time;
pub mod types;

pub use error::{AppError, ErrorCode, Result};
pub use events::{AppEvent, ChannelSink, EventSink, NullSink};
pub use id::new_id;
pub use redact::redact_url;
pub use settings::{
    DownloadSettings, ExportSettings, LogLevelSetting, LogSettings, NetSettings, PreviewSettings,
    ProxyMode, ProxySettings, ServerSettings, Settings, ThemeMode, UiSettings,
};
pub use time::now_ms;
pub use types::{
    DatasetId, Datum, LogLevel, TaskId, TaskKind, TaskLog, TaskProgress, TaskState,
    TaskStateChanged,
};
