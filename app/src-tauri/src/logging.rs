//! 日志初始化（按天滚动文件 + debug stdout + 14 天清理 + panic hook）。

use smk_core::{LogLevelSetting, now_ms};
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

const LOG_RETENTION_DAYS: u64 = 14;

/// 初始化全局日志订阅器并安装 panic hook。
pub fn init_logging(logs_dir: &Path, level: LogLevelSetting) -> Option<WorkerGuard> {
    let _ = fs::create_dir_all(logs_dir);
    cleanup_old_logs(logs_dir);

    let file_appender = tracing_appender::rolling::daily(logs_dir, "smk.log");
    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);

    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(level.as_str()));

    let file_layer = tracing_subscriber::fmt::layer()
        .with_writer(non_blocking)
        .with_ansi(false);

    #[cfg(debug_assertions)]
    {
        let stdout_layer = tracing_subscriber::fmt::layer().with_writer(std::io::stdout);
        let _ = tracing_subscriber::registry()
            .with(filter)
            .with(file_layer)
            .with(stdout_layer)
            .try_init();
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = tracing_subscriber::registry()
            .with(filter)
            .with(file_layer)
            .try_init();
    }

    let crash_dir = logs_dir.to_path_buf();
    std::panic::set_hook(Box::new(move |info| {
        let bt = std::backtrace::Backtrace::force_capture();
        tracing::error!("PANIC: {info}\n{bt}");
        let ts = now_ms();
        let crash_path = crash_dir.join(format!("crash-{ts}.txt"));
        let _ = fs::write(crash_path, format!("PANIC: {info}\n\nBacktrace:\n{bt}\n"));
    }));

    Some(guard)
}

fn cleanup_old_logs(logs_dir: &Path) {
    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(LOG_RETENTION_DAYS * 86400))
        .unwrap_or(SystemTime::UNIX_EPOCH);

    if let Ok(entries) = fs::read_dir(logs_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file()
                && let Ok(meta) = entry.metadata()
                && let Ok(modified) = meta.modified()
                && modified < cutoff
            {
                let _ = fs::remove_file(path);
            }
        }
    }
}
