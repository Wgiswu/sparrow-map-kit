//! 统一错误码与面向前端/CLI 的 [`AppError`] 类型。

use serde::{Deserialize, Serialize};
use std::fmt;

/// 全局错误码，序列化为 `SCREAMING_SNAKE_CASE`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    /// 未分类的内部错误
    Internal,
    /// 参数非法
    InvalidArgument,
    /// 资源不存在
    NotFound,
    /// 状态迁移非法
    InvalidState,
    /// 文件系统错误
    Io,
    /// SQLite 错误
    Db,
    /// 连接、超时、TLS 错误
    Network,
    /// 非预期的 HTTP 状态码
    HttpStatus,
    /// 401 / 403 / key 无效
    Auth,
    /// 429 持续出现
    RateLimited,
    /// 需要凭据但没有配置
    CredentialMissing,
    /// 几何无法解析或无效
    GeometryInvalid,
    /// 图源 TOML 校验失败
    SourceInvalid,
    /// 超过内存预算或格式上限
    TooLarge,
    /// 功能或格式不支持
    Unsupported,
    /// 被用户取消
    Canceled,
    /// 数据解析失败
    Parse,
    /// CDS 数据集许可尚未接受
    CdsLicenseNotAccepted,
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Self::Internal => "INTERNAL",
            Self::InvalidArgument => "INVALID_ARGUMENT",
            Self::NotFound => "NOT_FOUND",
            Self::InvalidState => "INVALID_STATE",
            Self::Io => "IO",
            Self::Db => "DB",
            Self::Network => "NETWORK",
            Self::HttpStatus => "HTTP_STATUS",
            Self::Auth => "AUTH",
            Self::RateLimited => "RATE_LIMITED",
            Self::CredentialMissing => "CREDENTIAL_MISSING",
            Self::GeometryInvalid => "GEOMETRY_INVALID",
            Self::SourceInvalid => "SOURCE_INVALID",
            Self::TooLarge => "TOO_LARGE",
            Self::Unsupported => "UNSUPPORTED",
            Self::Canceled => "CANCELED",
            Self::Parse => "PARSE",
            Self::CdsLicenseNotAccepted => "CDS_LICENSE_NOT_ACCEPTED",
        };
        f.write_str(s)
    }
}

/// 对外统一的错误结构。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct AppError {
    /// 错误码
    pub code: ErrorCode,
    /// 中文、面向用户的错误描述
    pub message: String,
    /// 可选技术细节
    pub detail: Option<String>,
}

/// `smk-core` 统一 Result 别名。
pub type Result<T> = std::result::Result<T, AppError>;

impl AppError {
    /// 构造一个新的 [`AppError`]。
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            detail: None,
        }
    }

    /// 附加技术细节。
    #[must_use]
    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// 构造内部错误（message 固定为 `"内部错误"`）。
    pub fn internal(e: impl fmt::Display) -> Self {
        Self::new(ErrorCode::Internal, "内部错误").with_detail(e.to_string())
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.detail {
            Some(detail) => write!(f, "[{}] {}: {}", self.code, self.message, detail),
            None => write!(f, "[{}] {}", self.code, self.message),
        }
    }
}

impl std::error::Error for AppError {}

impl From<std::io::Error> for AppError {
    fn from(err: std::io::Error) -> Self {
        Self::new(ErrorCode::Io, "文件读写失败").with_detail(err.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_error_json_format() {
        let err = AppError::new(ErrorCode::NotFound, "资源不存在");
        let json = serde_json::to_string(&err).expect("serialize AppError");
        assert_eq!(
            json,
            r#"{"code":"NOT_FOUND","message":"资源不存在","detail":null}"#
        );
    }

    #[test]
    fn app_error_with_detail_display() {
        let err = AppError::internal("boom");
        assert_eq!(err.code, ErrorCode::Internal);
        assert_eq!(err.message, "内部错误");
        assert_eq!(err.detail.as_deref(), Some("boom"));
        assert_eq!(err.to_string(), "[INTERNAL] 内部错误: boom");
    }
}
