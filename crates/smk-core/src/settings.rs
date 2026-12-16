//! 应用设置结构体、默认值、扁平化持久化辅助与校验。

use crate::error::{AppError, ErrorCode, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// 默认模拟现代 Chrome 的 User-Agent。
pub const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// 代理模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "lowercase")]
pub enum ProxyMode {
    /// 不使用代理
    None,
    /// 跟随系统代理
    #[default]
    System,
    /// HTTP 代理
    Http,
    /// SOCKS5 代理
    Socks5,
}

/// 代理设置。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", default)]
pub struct ProxySettings {
    /// 代理模式
    pub mode: ProxyMode,
    /// 代理地址（如 `http://127.0.0.1:7890`）
    pub url: String,
}

/// 网络设置。
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", default)]
pub struct NetSettings {
    /// 代理配置
    pub proxy: ProxySettings,
    /// User-Agent
    pub user_agent: String,
    /// 连接超时（毫秒）
    pub connect_timeout_ms: u32,
    /// 请求超时（毫秒）
    pub request_timeout_ms: u32,
}

impl Default for NetSettings {
    fn default() -> Self {
        Self {
            proxy: ProxySettings::default(),
            user_agent: DEFAULT_USER_AGENT.to_owned(),
            connect_timeout_ms: 5000,
            request_timeout_ms: 20000,
        }
    }
}

/// 下载默认设置。
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", default)]
pub struct DownloadSettings {
    /// 单个任务全局最大并发
    pub global_concurrency: u32,
    /// 单主机初始并发（HTTP/2 协商后最多自动扩至 4 倍）
    pub per_host_concurrency: u32,
    /// 原地重试次数
    pub retries: u8,
    /// 失败重跑轮数
    pub failure_rounds: u8,
    /// 同时运行的最大任务数
    pub max_running_tasks: u32,
}

impl Default for DownloadSettings {
    fn default() -> Self {
        Self {
            global_concurrency: 64,
            per_host_concurrency: 16,
            retries: 3,
            failure_rounds: 3,
            max_running_tasks: 3,
        }
    }
}

/// 导出设置。
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", default)]
pub struct ExportSettings {
    /// 导出内存预算（MB）
    pub memory_budget_mb: u32,
}

impl Default for ExportSettings {
    fn default() -> Self {
        Self {
            memory_budget_mb: 512,
        }
    }
}

/// 预览缓存设置。
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", default)]
pub struct PreviewSettings {
    /// `/live` 代理预览的内存 LRU 容量（MB）
    pub cache_mb: u32,
}

impl Default for PreviewSettings {
    fn default() -> Self {
        Self { cache_mb: 64 }
    }
}

/// 本地 HTTP 服务设置。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", default)]
pub struct ServerSettings {
    /// 监听端口（0 为随机端口）
    pub port: u16,
    /// 随应用启动
    pub auto_start: bool,
    /// 是否允许局域网设备访问
    pub lan: bool,
}

/// 界面主题模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    /// 跟随系统
    System,
    /// 浅色（暖白陶瓷默认）
    #[default]
    Light,
    /// 深色
    Dark,
}

/// 界面行为设置。
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", default)]
pub struct UiSettings {
    /// 主题模式
    pub theme: ThemeMode,
    /// 关闭主窗口时最小化到托盘
    pub close_to_tray: bool,
    /// 显示悬浮窗
    pub floating_window: bool,
    /// 是否已显示过首次最小化到托盘提示
    pub tray_hint_shown: bool,
    /// 自动检查更新
    pub auto_check_update: bool,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            theme: ThemeMode::Light,
            close_to_tray: true,
            floating_window: false,
            tray_hint_shown: false,
            auto_check_update: true,
        }
    }
}

/// 日志级别设置。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "lowercase")]
pub enum LogLevelSetting {
    /// 调试
    Debug,
    /// 信息
    #[default]
    Info,
    /// 警告
    Warn,
}

impl LogLevelSetting {
    /// 转为 tracing `EnvFilter` 级别文本。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Debug => "debug",
            Self::Info => "info",
            Self::Warn => "warn",
        }
    }
}

/// 日志设置。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", default)]
pub struct LogSettings {
    /// 日志级别
    pub level: LogLevelSetting,
}

/// 全局应用设置（存于 catalog `settings` 表）。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// 网络设置
    pub net: NetSettings,
    /// 下载设置
    pub download: DownloadSettings,
    /// 导出设置
    pub export: ExportSettings,
    /// 预览设置
    pub preview: PreviewSettings,
    /// 本地服务设置
    pub server: ServerSettings,
    /// 界面设置
    pub ui: UiSettings,
    /// 日志设置
    pub log: LogSettings,
}

impl Settings {
    /// 校验设置值范围是否合法。
    pub fn validate(&self) -> Result<()> {
        if !(1000..=120_000).contains(&self.net.connect_timeout_ms) {
            return Err(AppError::new(
                ErrorCode::InvalidArgument,
                "连接超时必须在 1000–120000 毫秒之间",
            ));
        }
        if !(1000..=120_000).contains(&self.net.request_timeout_ms) {
            return Err(AppError::new(
                ErrorCode::InvalidArgument,
                "请求超时必须在 1000–120000 毫秒之间",
            ));
        }
        if !(1..=256).contains(&self.download.global_concurrency) {
            return Err(AppError::new(
                ErrorCode::InvalidArgument,
                "全局并发数必须在 1–256 之间",
            ));
        }
        if !(1..=256).contains(&self.download.per_host_concurrency) {
            return Err(AppError::new(
                ErrorCode::InvalidArgument,
                "每主机并发数必须在 1–256 之间",
            ));
        }
        if self.download.retries > 20 {
            return Err(AppError::new(
                ErrorCode::InvalidArgument,
                "重试次数不能超过 20",
            ));
        }
        if self.download.failure_rounds > 20 {
            return Err(AppError::new(
                ErrorCode::InvalidArgument,
                "失败轮次数不能超过 20",
            ));
        }
        if !(1..=16).contains(&self.download.max_running_tasks) {
            return Err(AppError::new(
                ErrorCode::InvalidArgument,
                "同时运行任务数必须在 1–16 之间",
            ));
        }
        if !(64..=8192).contains(&self.export.memory_budget_mb) {
            return Err(AppError::new(
                ErrorCode::InvalidArgument,
                "导出内存预算必须在 64–8192 MB 之间",
            ));
        }
        if !(8..=2048).contains(&self.preview.cache_mb) {
            return Err(AppError::new(
                ErrorCode::InvalidArgument,
                "预览缓存大小必须在 8–2048 MB 之间",
            ));
        }
        if matches!(self.net.proxy.mode, ProxyMode::Http | ProxyMode::Socks5)
            && self.net.proxy.url.trim().is_empty()
        {
            return Err(AppError::new(
                ErrorCode::InvalidArgument,
                "已选择代理模式，请填写代理 URL",
            ));
        }
        Ok(())
    }

    /// 对当前设置应用局部 JSON patch（深度合并后校验）。
    pub fn apply_patch(&mut self, patch: Value) -> Result<()> {
        let mut base = serde_json::to_value(&*self).map_err(AppError::internal)?;
        merge_json(&mut base, patch);
        let updated: Self = serde_json::from_value(base).map_err(|e| {
            AppError::new(ErrorCode::InvalidArgument, "设置格式无效").with_detail(e.to_string())
        })?;
        updated.validate()?;
        *self = updated;
        Ok(())
    }

    /// 展平为点分键值对，用于逐行存入 `settings` 表。
    pub fn flatten(&self) -> Result<Vec<(String, Value)>> {
        let val = serde_json::to_value(self).map_err(AppError::internal)?;
        let mut out = Vec::new();
        flatten_value("", &val, &mut out);
        Ok(out)
    }

    /// 从点分键值对组装 [`Settings`]；未知键忽略，缺失键使用默认值。
    pub fn from_flat<I>(entries: I) -> Self
    where
        I: IntoIterator<Item = (String, Value)>,
    {
        let mut root = serde_json::to_value(Self::default()).unwrap_or(Value::Object(Map::new()));
        for (key, val) in entries {
            insert_dotted(&mut root, &key, val);
        }
        serde_json::from_value(root).unwrap_or_default()
    }
}

fn merge_json(base: &mut Value, patch: Value) {
    match (base, patch) {
        (Value::Object(base_map), Value::Object(patch_map)) => {
            for (k, v) in patch_map {
                match base_map.get_mut(&k) {
                    Some(existing) => merge_json(existing, v),
                    None => {
                        base_map.insert(k, v);
                    }
                }
            }
        }
        (base_slot, patch_val) => {
            *base_slot = patch_val;
        }
    }
}

fn flatten_value(prefix: &str, val: &Value, out: &mut Vec<(String, Value)>) {
    if let Value::Object(map) = val {
        for (k, v) in map {
            let next = if prefix.is_empty() {
                k.clone()
            } else {
                format!("{prefix}.{k}")
            };
            flatten_value(&next, v, out);
        }
    } else if !prefix.is_empty() {
        out.push((prefix.to_owned(), val.clone()));
    }
}

fn insert_dotted(root: &mut Value, key: &str, val: Value) {
    let mut parts = key.split('.').peekable();
    let mut cur = root;
    while let Some(part) = parts.next() {
        let Value::Object(map) = cur else {
            return;
        };
        if parts.peek().is_none() {
            if map.contains_key(part) {
                map.insert(part.to_owned(), val);
            }
            return;
        }
        let Some(next) = map.get_mut(part) else {
            return;
        };
        cur = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn flatten_and_restore_roundtrip() {
        let mut s = Settings::default();
        s.download.global_concurrency = 64;
        s.ui.theme = ThemeMode::Dark;
        s.net.proxy.mode = ProxyMode::Http;
        s.net.proxy.url = "http://127.0.0.1:7890".to_owned();

        let flat = s.flatten().expect("flatten");
        assert!(
            flat.iter()
                .any(|(k, v)| k == "net.proxy.mode" && v == "http")
        );

        let mut with_unknown = flat;
        with_unknown.push(("unknown.extra.key".to_owned(), json!(123)));
        let restored = Settings::from_flat(with_unknown);
        assert_eq!(restored, s);
    }

    #[test]
    fn partial_patch_and_validation() {
        let mut s = Settings::default();
        s.apply_patch(json!({ "download": { "globalConcurrency": 16 } }))
            .expect("valid patch");
        assert_eq!(s.download.global_concurrency, 16);
        assert_eq!(s.download.per_host_concurrency, 16);

        let err = s
            .apply_patch(json!({ "download": { "globalConcurrency": 999 } }))
            .expect_err("invalid concurrency");
        assert_eq!(err.code, ErrorCode::InvalidArgument);
    }
}
