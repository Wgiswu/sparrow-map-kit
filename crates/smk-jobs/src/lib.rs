//! 通用异步任务调度引擎、进度聚合器与任务日志记录器。

pub mod logger;
pub mod manager;
pub mod progress;

pub use logger::TaskLogger;
pub use manager::{
    FailedTile, Job, JobContext, JobFactory, JobManager, JobOutcome, TaskDetail, TaskSummary,
    ZoomProgress,
};
pub use progress::ProgressReporter;
