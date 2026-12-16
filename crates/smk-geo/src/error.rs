//! 地理与几何模块错误类型。

use smk_core::{AppError, ErrorCode};
use thiserror::Error;

/// `smk-geo` 错误枚举。
#[derive(Debug, Error)]
pub enum GeoError {
    /// 几何无效（越界、少于 3 个点、跨越 180° 经线等）
    #[error("几何无效: {0}")]
    GeometryInvalid(String),
    /// 参数非法
    #[error("参数非法: {0}")]
    InvalidArgument(String),
    /// 功能或坐标系不支持
    #[error("暂不支持: {0}")]
    Unsupported(String),
    /// 文件读取失败
    #[error("IO 错误: {0}")]
    Io(#[from] std::io::Error),
}

impl From<GeoError> for AppError {
    fn from(err: GeoError) -> Self {
        match &err {
            GeoError::GeometryInvalid(msg) => Self::new(ErrorCode::GeometryInvalid, msg.clone()),
            GeoError::InvalidArgument(msg) => Self::new(ErrorCode::InvalidArgument, msg.clone()),
            GeoError::Unsupported(msg) => Self::new(ErrorCode::Unsupported, msg.clone()),
            GeoError::Io(e) => {
                Self::new(ErrorCode::Io, "读取区域文件失败").with_detail(e.to_string())
            }
        }
    }
}
