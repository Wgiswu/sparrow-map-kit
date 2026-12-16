//! 存储层错误类型。

use smk_core::{AppError, ErrorCode};
use thiserror::Error;

/// `smk-store` 错误枚举。
#[derive(Debug, Error)]
pub enum StoreError {
    /// SQLite 错误
    #[error("数据库错误: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// 数据库迁移错误
    #[error("数据库迁移失败: {0}")]
    Migration(#[from] rusqlite_migration::Error),
    /// 文件 IO 错误
    #[error("文件读写失败: {0}")]
    Io(#[from] std::io::Error),
    /// 序列化错误
    #[error("数据序列化失败: {0}")]
    Serde(#[from] serde_json::Error),
    /// 应用逻辑错误
    #[error("{0}")]
    App(#[from] AppError),
    /// MBTiles 格式无效
    #[error("无效的 MBTiles 文件: {0}")]
    InvalidMbtiles(String),
    /// 后台工作线程已关闭
    #[error("存储工作线程已关闭")]
    ChannelClosed,
}

impl From<StoreError> for AppError {
    fn from(err: StoreError) -> Self {
        match err {
            StoreError::App(e) => e,
            StoreError::Sqlite(e) => {
                Self::new(ErrorCode::Db, "数据库操作失败").with_detail(e.to_string())
            }
            StoreError::Migration(e) => {
                Self::new(ErrorCode::Db, "数据库迁移失败").with_detail(e.to_string())
            }
            StoreError::Io(e) => {
                Self::new(ErrorCode::Io, "工作区文件读写失败").with_detail(e.to_string())
            }
            StoreError::Serde(e) => {
                Self::new(ErrorCode::Parse, "配置或元数据解析失败").with_detail(e.to_string())
            }
            StoreError::InvalidMbtiles(msg) => Self::new(ErrorCode::InvalidArgument, msg),
            StoreError::ChannelClosed => Self::new(ErrorCode::Internal, "存储写入通道已关闭"),
        }
    }
}
