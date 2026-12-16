//! 网络层错误类型。

use smk_core::{AppError, ErrorCode};
use thiserror::Error;

/// `smk-net` 错误枚举。
#[derive(Debug, Error)]
pub enum NetError {
    /// HTTP 客户端构建或请求失败
    #[error("网络请求失败: {0}")]
    Reqwest(#[from] reqwest::Error),
    /// 代理配置或 URL 非法
    #[error("代理配置无效: {0}")]
    InvalidProxy(String),
}

impl From<NetError> for AppError {
    fn from(err: NetError) -> Self {
        match err {
            NetError::Reqwest(e) => {
                Self::new(ErrorCode::Network, "网络请求失败").with_detail(e.to_string())
            }
            NetError::InvalidProxy(msg) => Self::new(ErrorCode::InvalidArgument, msg),
        }
    }
}
