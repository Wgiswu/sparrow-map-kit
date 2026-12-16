//! 图源 TOML 定义、URL 模板编译渲染与图源注册表。

use crate::creds::CredStore;
use dashmap::DashMap;
use http::HeaderMap;
use http::header::{HeaderName, HeaderValue};
use regex::Regex;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use smk_core::{AppError, Datum, ErrorCode, now_ms};
use smk_geo::{TileCoord, TmsId, quadkey, tms_row};
use smk_net::{FetchOutcome, HttpPool, redact_url, sniff};
use smk_store::Catalog;
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::sync::{Arc, LazyLock};
use tokio_util::sync::CancellationToken;

include!(concat!(env!("OUT_DIR"), "/builtin_sources.rs"));

static ID_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9-]{1,63}$").expect("valid source id regex"));
static HASH_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^xxh3:[0-9a-f]{32}$").expect("valid xxh3 hash regex"));
static LEGACY_NUM_RANGE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{(\d)-(\d)\}").expect("valid numeric range regex"));
static LEGACY_ALPHA_RANGE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{([a-z])-([a-z])\}").expect("valid alpha range regex"));

/// 图源类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    /// XYZ / TMS / Quadkey 瓦片模板
    #[default]
    Xyz,
    /// WMS 1.1/1.3（M3 实现）
    Wms,
}

/// 图源声明格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "lowercase")]
pub enum SourceFormat {
    /// PNG
    Png,
    /// JPEG
    Jpeg,
    /// WebP
    Webp,
    /// 按 magic bytes 自动嗅探
    #[default]
    Auto,
}

/// 图源并发与 QPS 限制。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(deny_unknown_fields, default)]
pub struct SourceLimits {
    /// 建议最大并发
    pub concurrency: u32,
    /// 每秒请求上限（0 表示不限）
    pub qps: u32,
}

impl Default for SourceLimits {
    fn default() -> Self {
        Self {
            concurrency: 16,
            qps: 0,
        }
    }
}

/// 空瓦片判定规则。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(deny_unknown_fields, default)]
pub struct SourceEmpty {
    /// 视为空瓦片的哈希列表（`"xxh3:<32位hex>"`）
    pub hashes: Vec<String>,
    /// 小于该字节数视为空瓦片
    pub min_bytes: u32,
}

/// 图源鉴权参数绑定。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(deny_unknown_fields, default)]
pub struct SourceAuth {
    /// URL 参数名（例如 `"tk"`）
    pub param: Option<String>,
    /// 凭据管理器中的账号名（例如 `"tianditu"`）
    pub credential: Option<String>,
}

/// 图源 TOML 完整定义（未知字段直接报错）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceDef {
    /// 全局唯一 ID
    pub id: String,
    /// 显示名称
    pub name: String,
    /// 分组名称
    #[serde(default = "default_group")]
    pub group: String,
    /// 图源种类
    #[serde(default)]
    pub kind: SourceKind,
    /// URL 模板
    pub url: String,
    /// 子域名列表
    #[serde(default)]
    pub subdomains: Vec<String>,
    /// 瓦片矩阵集
    #[serde(default = "default_tms")]
    pub tms: TmsId,
    /// 大地基准
    #[serde(default = "default_datum")]
    pub datum: Datum,
    /// 声明的图像格式
    #[serde(default)]
    pub format: SourceFormat,
    /// 缩放级别范围 `[min, max]`
    #[serde(default = "default_zoom")]
    pub zoom: [u8; 2],
    /// 瓦片像素尺寸
    #[serde(default = "default_tile_size")]
    pub tile_size: u32,
    /// 自定义请求头
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// 版权声明
    #[serde(default)]
    pub attribution: String,
    /// 使用提示（存在时 UI 上显著提示并要求勾选确认）
    #[serde(default)]
    pub notice: String,
    /// 限速配置
    #[serde(default)]
    pub limits: SourceLimits,
    /// 空瓦片过滤配置
    #[serde(default)]
    pub empty: SourceEmpty,
    /// 凭据配置
    #[serde(default)]
    pub auth: Option<SourceAuth>,
}

fn default_group() -> String {
    "自定义".to_owned()
}
const fn default_tms() -> TmsId {
    TmsId::WebMercatorQuad
}
const fn default_datum() -> Datum {
    Datum::Wgs84
}
const fn default_zoom() -> [u8; 2] {
    [0, 18]
}
const fn default_tile_size() -> u32 {
    256
}

/// 图源校验错误（带 TOML 字段路径）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceError {
    /// 出错字段路径
    pub path: String,
    /// 错误说明
    pub msg: String,
}

impl std::fmt::Display for SourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.path, self.msg)
    }
}

impl std::error::Error for SourceError {}

impl From<SourceError> for AppError {
    fn from(err: SourceError) -> Self {
        Self::new(ErrorCode::SourceInvalid, "图源配置无效").with_detail(err.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Seg {
    Lit(Box<str>),
    Z,
    X,
    Y,
    NegY,
    S,
    Quadkey,
    Key,
    Bbox,
    Width,
    Height,
}

/// 已预编译的零分配 URL 模板。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlTemplate {
    segs: Vec<Seg>,
    needs_key: bool,
    uses_subdomain: bool,
    uses_wms_vars: bool,
}

impl UrlTemplate {
    /// 解析并编译 URL 模板，未知占位符返回 `SourceError`。
    pub fn compile(s: &str) -> Result<Self, SourceError> {
        let mut segs = Vec::new();
        let mut needs_key = false;
        let mut uses_subdomain = false;
        let mut uses_wms_vars = false;

        let mut rest = s;
        while let Some(open) = rest.find('{') {
            if open > 0 {
                segs.push(Seg::Lit(rest[..open].into()));
            }
            let after_open = &rest[open + 1..];
            let Some(close) = after_open.find('}') else {
                return Err(SourceError {
                    path: "url".to_owned(),
                    msg: "URL 模板存在未闭合的 '{'".to_owned(),
                });
            };
            let token = &after_open[..close];
            let seg = match token {
                "z" => Seg::Z,
                "x" => Seg::X,
                "y" => Seg::Y,
                "-y" => Seg::NegY,
                "s" => {
                    uses_subdomain = true;
                    Seg::S
                }
                "quadkey" => Seg::Quadkey,
                "key" => {
                    needs_key = true;
                    Seg::Key
                }
                "bbox" => {
                    uses_wms_vars = true;
                    Seg::Bbox
                }
                "width" => {
                    uses_wms_vars = true;
                    Seg::Width
                }
                "height" => {
                    uses_wms_vars = true;
                    Seg::Height
                }
                unknown => {
                    return Err(SourceError {
                        path: "url".to_owned(),
                        msg: format!("未知占位符 {{{unknown}}}"),
                    });
                }
            };
            segs.push(seg);
            rest = &after_open[close + 1..];
        }
        if !rest.is_empty() {
            segs.push(Seg::Lit(rest.into()));
        }

        Ok(Self {
            segs,
            needs_key,
            uses_subdomain,
            uses_wms_vars,
        })
    }

    /// 是否需要凭据。
    #[must_use]
    pub const fn needs_key(&self) -> bool {
        self.needs_key
    }

    /// 将模板渲染进复用缓冲区 `out`（调用前先 `out.clear()`）。
    pub fn render(
        &self,
        t: TileCoord,
        subdomains: &[String],
        key: Option<&str>,
        out: &mut String,
    ) -> Result<(), AppError> {
        out.clear();
        for seg in &self.segs {
            match seg {
                Seg::Lit(lit) => out.push_str(lit),
                Seg::Z => {
                    let _ = write!(out, "{}", t.z);
                }
                Seg::X => {
                    let _ = write!(out, "{}", t.x);
                }
                Seg::Y => {
                    let _ = write!(out, "{}", t.y);
                }
                Seg::NegY => {
                    let _ = write!(out, "{}", tms_row(t));
                }
                Seg::S => {
                    if subdomains.is_empty() {
                        return Err(AppError::new(
                            ErrorCode::SourceInvalid,
                            "URL 使用了 {s} 但未配置 subdomains",
                        ));
                    }
                    let idx = (usize::try_from(t.x).unwrap_or(0)
                        + usize::try_from(t.y).unwrap_or(0))
                        % subdomains.len();
                    out.push_str(&subdomains[idx]);
                }
                Seg::Quadkey => {
                    out.push_str(&quadkey(t));
                }
                Seg::Key => {
                    let k = key.ok_or_else(|| {
                        AppError::new(ErrorCode::CredentialMissing, "缺少图源所需的 API Key")
                    })?;
                    out.push_str(k);
                }
                Seg::Bbox | Seg::Width | Seg::Height => {
                    return Err(AppError::new(
                        ErrorCode::Unsupported,
                        "WMS {bbox}/{width}/{height} 占位符将在后续里程碑支持",
                    ));
                }
            }
        }
        Ok(())
    }
}

impl SourceDef {
    /// 解析 TOML 文本并执行规范化（旧式区间写法展开）与校验。
    pub fn from_toml_str(raw: &str) -> Result<Self, SourceError> {
        let mut def: Self = toml::from_str(raw).map_err(|e| SourceError {
            path: extract_toml_field(e.message()),
            msg: e.message().to_owned(),
        })?;
        def.normalize_legacy_ranges();
        def.validate()?;
        Ok(def)
    }

    /// 展开 `{1-4}` / `{a-c}` 为 `subdomains` 并替换成 `{s}`。
    pub fn normalize_legacy_ranges(&mut self) {
        if let Some(caps) = LEGACY_NUM_RANGE_RE.captures(&self.url) {
            let start: u8 = caps[1].parse().unwrap_or(0);
            let end: u8 = caps[2].parse().unwrap_or(0);
            if start <= end && self.subdomains.is_empty() {
                self.subdomains = (start..=end).map(|n| n.to_string()).collect();
            }
            self.url = LEGACY_NUM_RANGE_RE.replace(&self.url, "{s}").into_owned();
        } else if let Some(caps) = LEGACY_ALPHA_RANGE_RE.captures(&self.url) {
            let start = caps[1].chars().next().unwrap_or('a');
            let end = caps[2].chars().next().unwrap_or('a');
            if start <= end && self.subdomains.is_empty() {
                self.subdomains = (start..=end).map(|c| c.to_string()).collect();
            }
            self.url = LEGACY_ALPHA_RANGE_RE.replace(&self.url, "{s}").into_owned();
        }
    }

    /// 按 H.1 规格校验图源配置。
    pub fn validate(&self) -> Result<(), SourceError> {
        if !ID_RE.is_match(&self.id) {
            return Err(SourceError {
                path: "id".to_owned(),
                msg: "id 必须匹配 ^[a-z0-9][a-z0-9-]{1,63}$".to_owned(),
            });
        }
        if self.name.trim().is_empty() {
            return Err(SourceError {
                path: "name".to_owned(),
                msg: "名称不能为空".to_owned(),
            });
        }
        if !self.url.starts_with("http://") && !self.url.starts_with("https://") {
            return Err(SourceError {
                path: "url".to_owned(),
                msg: "URL 必须以 http:// 或 https:// 开头".to_owned(),
            });
        }

        let tpl = UrlTemplate::compile(&self.url)?;
        if tpl.uses_subdomain && self.subdomains.is_empty() {
            return Err(SourceError {
                path: "subdomains".to_owned(),
                msg: "URL 包含 {s} 时 subdomains 不能为空".to_owned(),
            });
        }
        if tpl.needs_key
            && self
                .auth
                .as_ref()
                .and_then(|a| a.credential.as_deref())
                .is_none_or(|c| c.trim().is_empty())
        {
            return Err(SourceError {
                path: "auth.credential".to_owned(),
                msg: "URL 包含 {key} 时必须设置 auth.credential".to_owned(),
            });
        }
        if tpl.uses_wms_vars && self.kind != SourceKind::Wms {
            return Err(SourceError {
                path: "kind".to_owned(),
                msg: "使用了 WMS 占位符但 kind 不是 wms".to_owned(),
            });
        }
        if self.zoom[0] > self.zoom[1] || self.zoom[1] > 24 {
            return Err(SourceError {
                path: "zoom".to_owned(),
                msg: "缩放范围必须满足 0 <= min <= max <= 24".to_owned(),
            });
        }
        if self.limits.concurrency == 0 || self.limits.concurrency > 256 {
            return Err(SourceError {
                path: "limits.concurrency".to_owned(),
                msg: "concurrency 必须在 1..=256 之间".to_owned(),
            });
        }
        for (i, h) in self.empty.hashes.iter().enumerate() {
            if !HASH_RE.is_match(h) {
                return Err(SourceError {
                    path: format!("empty.hashes[{i}]"),
                    msg: "格式必须为 xxh3:<32位小写十六进制>".to_owned(),
                });
            }
        }
        for (k, v) in &self.headers {
            if HeaderName::from_bytes(k.as_bytes()).is_err() || HeaderValue::from_str(v).is_err() {
                return Err(SourceError {
                    path: format!("headers.{k}"),
                    msg: "HTTP 请求头名或值无效".to_owned(),
                });
            }
        }
        Ok(())
    }

    /// 构造 HTTP 请求头映射。
    #[must_use]
    pub fn header_map(&self) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (k, v) in &self.headers {
            if let (Ok(name), Ok(val)) = (
                HeaderName::from_bytes(k.as_bytes()),
                HeaderValue::from_str(v),
            ) {
                map.insert(name, val);
            }
        }
        map
    }

    /// 编译其 URL 模板。
    pub fn compile_template(&self) -> Result<UrlTemplate, AppError> {
        UrlTemplate::compile(&self.url).map_err(AppError::from)
    }
}

fn extract_toml_field(msg: &str) -> String {
    if let Some(rest) = msg.split("unknown field `").nth(1)
        && let Some(field) = rest.split('`').next()
    {
        return field.to_owned();
    }
    "toml".to_owned()
}

/// 暴露给前端与 CLI 的图源视图信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct SourceInfo {
    /// 图源 ID
    pub id: String,
    /// 显示名称
    pub name: String,
    /// 分组
    pub group: String,
    /// 类型
    pub kind: SourceKind,
    /// 坐标基准
    pub datum: Datum,
    /// 矩阵集
    pub tms: TmsId,
    /// 缩放级别 `[min, max]`
    pub zoom: [u8; 2],
    /// 瓦片像素尺寸
    pub tile_size: u32,
    /// 声明格式
    pub format: SourceFormat,
    /// 版权声明
    pub attribution: String,
    /// 提示文字
    pub notice: String,
    /// 限速建议
    pub limits: SourceLimits,
    /// 是否内置图源
    pub builtin: bool,
    /// 是否已启用
    pub enabled: bool,
    /// 是否收藏
    pub favorite: bool,
    /// 是否被用户自定义覆盖了内置定义
    pub overridden: bool,
    /// 是否需要凭据
    pub needs_credential: bool,
    /// 所需凭据名称
    pub credential_name: Option<String>,
    /// 所需凭据是否已配置
    pub has_credential: bool,
}

/// 图源单瓦片实测结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct SourceTestResult {
    /// HTTP 状态码（或逻辑状态）
    pub status: u16,
    /// 耗时（毫秒）
    pub millis: u32,
    /// 响应字节数
    pub bytes: u64,
    /// 嗅探到的格式
    pub format: Option<String>,
    /// `Content-Type`
    pub content_type: Option<String>,
    /// 已脱敏的请求 URL
    pub url: String,
}

#[derive(Debug, Clone)]
struct Entry {
    def: SourceDef,
    raw_toml: String,
    builtin: bool,
    enabled: bool,
    favorite: bool,
    overridden: bool,
}

/// 图源注册表（内存缓存 + Catalog 持久化）。
#[derive(Clone, Debug)]
pub struct SourceRegistry {
    entries: Arc<DashMap<String, Entry>>,
    catalog: Catalog,
}

impl SourceRegistry {
    /// 加载内置图源并与 Catalog 中的用户图源及收藏合并。
    pub async fn load(catalog: Catalog) -> Result<Self, AppError> {
        let entries = DashMap::new();
        let mut builtin_ids = HashSet::new();

        for (file, raw) in BUILTIN {
            let def = SourceDef::from_toml_str(raw)
                .map_err(|e| AppError::internal(format!("内置图源 {file} 解析失败: {e}")))?;
            builtin_ids.insert(def.id.clone());
            entries.insert(
                def.id.clone(),
                Entry {
                    def,
                    raw_toml: (*raw).to_owned(),
                    builtin: true,
                    enabled: true,
                    favorite: false,
                    overridden: false,
                },
            );
        }

        let (user_rows, fav_ids) = catalog
            .read(|conn| {
                let mut ustmt = conn.prepare("SELECT id, toml, enabled FROM sources_user")?;
                let user_rows = ustmt
                    .query_map([], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, i64>(2)? != 0,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;

                let mut fstmt = conn.prepare("SELECT id FROM source_favorites")?;
                let fav_ids = fstmt
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok((user_rows, fav_ids))
            })
            .await
            .map_err(AppError::from)?;

        for (id, toml_str, enabled) in user_rows {
            if toml_str.trim().is_empty() {
                if let Some(mut existing) = entries.get_mut(&id) {
                    existing.enabled = enabled;
                }
                continue;
            }
            if let Ok(def) = SourceDef::from_toml_str(&toml_str) {
                let is_builtin = builtin_ids.contains(&def.id);
                entries.insert(
                    def.id.clone(),
                    Entry {
                        def,
                        raw_toml: toml_str,
                        builtin: is_builtin,
                        enabled,
                        favorite: false,
                        overridden: is_builtin,
                    },
                );
            }
        }

        for fid in fav_ids {
            if let Some(mut e) = entries.get_mut(&fid) {
                e.favorite = true;
            }
        }

        Ok(Self {
            entries: Arc::new(entries),
            catalog,
        })
    }

    /// 按 id 获取图源定义。
    #[must_use]
    pub fn get(&self, id: &str) -> Option<SourceDef> {
        self.entries.get(id).map(|e| e.def.clone())
    }

    /// 获取图源当前使用的 TOML 文本。
    pub fn get_toml(&self, id: &str) -> Result<String, AppError> {
        self.entries
            .get(id)
            .map(|e| e.raw_toml.clone())
            .ok_or_else(|| AppError::new(ErrorCode::NotFound, format!("图源 {id} 不存在")))
    }

    /// 列出全部图源信息（收藏置顶，再按分组与名称排序）。
    #[must_use]
    pub fn list(&self, creds: &CredStore) -> Vec<SourceInfo> {
        let mut out: Vec<SourceInfo> = self
            .entries
            .iter()
            .map(|item| entry_to_info(item.value(), creds))
            .collect();
        out.sort_by(|a, b| {
            b.favorite
                .cmp(&a.favorite)
                .then_with(|| a.group.cmp(&b.group))
                .then_with(|| a.name.cmp(&b.name))
        });
        out
    }

    /// 新增或更新用户图源 TOML。
    pub async fn upsert(&self, toml_str: &str, creds: &CredStore) -> Result<SourceInfo, AppError> {
        let def = SourceDef::from_toml_str(toml_str).map_err(AppError::from)?;
        let id = def.id.clone();
        let now = now_ms();
        let raw_owned = toml_str.to_owned();

        let prev = self
            .entries
            .get(&id)
            .map(|e| (e.builtin, e.enabled, e.favorite));
        let (builtin, enabled, favorite) = prev.unwrap_or((false, true, false));

        let id_db = id.clone();
        let raw_db = raw_owned.clone();
        self.catalog
            .write(move |tx| {
                tx.execute(
                    "INSERT OR REPLACE INTO sources_user(id, toml, enabled, updated_at) VALUES (?1, ?2, ?3, ?4)",
                    params![id_db, raw_db, i64::from(enabled), now],
                )?;
                Ok(())
            })
            .await
            .map_err(AppError::from)?;

        let entry = Entry {
            def,
            raw_toml: raw_owned,
            builtin,
            enabled,
            favorite,
            overridden: builtin,
        };
        let info = entry_to_info(&entry, creds);
        self.entries.insert(id, entry);
        Ok(info)
    }

    /// 删除自定义图源或重置被覆盖的内置图源；纯内置图源不可删除。
    pub async fn delete(&self, id: &str) -> Result<(), AppError> {
        let Some(existing) = self.entries.get(id).map(|e| (e.builtin, e.overridden)) else {
            return Err(AppError::new(
                ErrorCode::NotFound,
                format!("图源 {id} 不存在"),
            ));
        };
        if existing.0 && !existing.1 {
            return Err(AppError::new(
                ErrorCode::InvalidArgument,
                "内置图源不可删除，只能禁用",
            ));
        }

        let did = id.to_owned();
        self.catalog
            .write(move |tx| {
                tx.execute("DELETE FROM sources_user WHERE id=?1", params![did])?;
                tx.execute("DELETE FROM source_favorites WHERE id=?1", params![did])?;
                Ok(())
            })
            .await
            .map_err(AppError::from)?;

        if existing.0 {
            // 恢复内置图源原始定义
            if let Some((_, raw)) = BUILTIN
                .iter()
                .find(|(_, raw)| SourceDef::from_toml_str(raw).is_ok_and(|d| d.id == id))
                && let Ok(def) = SourceDef::from_toml_str(raw)
            {
                self.entries.insert(
                    id.to_owned(),
                    Entry {
                        def,
                        raw_toml: (*raw).to_owned(),
                        builtin: true,
                        enabled: true,
                        favorite: false,
                        overridden: false,
                    },
                );
            }
        } else {
            self.entries.remove(id);
        }
        Ok(())
    }

    /// 设置图源启用/禁用状态。
    pub async fn set_enabled(&self, id: &str, enabled: bool) -> Result<(), AppError> {
        let Some(mut entry) = self.entries.get_mut(id) else {
            return Err(AppError::new(
                ErrorCode::NotFound,
                format!("图源 {id} 不存在"),
            ));
        };
        entry.enabled = enabled;
        let toml_to_store = if entry.overridden || !entry.builtin {
            entry.raw_toml.clone()
        } else {
            String::new()
        };
        drop(entry);

        let sid = id.to_owned();
        let now = now_ms();
        self.catalog
            .write(move |tx| {
                let exists: Option<String> = tx
                    .query_row(
                        "SELECT id FROM sources_user WHERE id=?1",
                        params![sid],
                        |r| r.get(0),
                    )
                    .optional()?;
                if exists.is_some() {
                    tx.execute(
                        "UPDATE sources_user SET enabled=?1, updated_at=?2 WHERE id=?3",
                        params![i64::from(enabled), now, sid],
                    )?;
                } else {
                    tx.execute(
                        "INSERT INTO sources_user(id, toml, enabled, updated_at) VALUES (?1, ?2, ?3, ?4)",
                        params![sid, toml_to_store, i64::from(enabled), now],
                    )?;
                }
                Ok(())
            })
            .await
            .map_err(AppError::from)
    }

    /// 设置图源收藏状态。
    pub async fn set_favorite(&self, id: &str, favorite: bool) -> Result<(), AppError> {
        let Some(mut entry) = self.entries.get_mut(id) else {
            return Err(AppError::new(
                ErrorCode::NotFound,
                format!("图源 {id} 不存在"),
            ));
        };
        entry.favorite = favorite;
        drop(entry);

        let sid = id.to_owned();
        self.catalog
            .write(move |tx| {
                if favorite {
                    tx.execute(
                        "INSERT OR IGNORE INTO source_favorites(id) VALUES (?1)",
                        params![sid],
                    )?;
                } else {
                    tx.execute("DELETE FROM source_favorites WHERE id=?1", params![sid])?;
                }
                Ok(())
            })
            .await
            .map_err(AppError::from)
    }

    /// 测试图源单瓦片请求（返回状态码、耗时、格式与脱敏 URL）。
    pub async fn test_tile(
        &self,
        id: &str,
        z: u8,
        x: u32,
        y: u32,
        http: &HttpPool,
        creds: &CredStore,
    ) -> Result<SourceTestResult, AppError> {
        let def = self
            .get(id)
            .ok_or_else(|| AppError::new(ErrorCode::NotFound, format!("图源 {id} 不存在")))?;
        let tpl = def.compile_template()?;
        let key = if tpl.needs_key() {
            let cred_name = def
                .auth
                .as_ref()
                .and_then(|a| a.credential.as_deref())
                .ok_or_else(|| AppError::new(ErrorCode::CredentialMissing, "图源未绑定凭据名称"))?;
            let val = creds.get(cred_name).ok_or_else(|| {
                AppError::new(
                    ErrorCode::CredentialMissing,
                    format!("请先在设置页配置凭据: {cred_name}"),
                )
            })?;
            Some(val)
        } else {
            None
        };

        let mut url = String::with_capacity(128);
        tpl.render(
            TileCoord { z, x, y },
            &def.subdomains,
            key.as_deref(),
            &mut url,
        )?;
        let redacted = redact_url(&url);
        let headers = def.header_map();
        let cancel = CancellationToken::new();

        match http.fetch(&url, &headers, &cancel).await {
            FetchOutcome::Ok {
                bytes,
                content_type,
                millis,
                ..
            } => Ok(SourceTestResult {
                status: 200,
                millis,
                bytes: bytes.len() as u64,
                format: sniff(&bytes).map(|f| f.ext().to_owned()),
                content_type,
                url: redacted,
            }),
            FetchOutcome::Empty { status } => Ok(SourceTestResult {
                status,
                millis: 0,
                bytes: 0,
                format: None,
                content_type: None,
                url: redacted,
            }),
            FetchOutcome::Denied { status } => Err(AppError::new(
                ErrorCode::Auth,
                format!("图源返回鉴权拒绝 HTTP {status}"),
            )
            .with_detail(redacted)),
            FetchOutcome::Blocked { reason } => Err(AppError::new(
                ErrorCode::Auth,
                format!("疑似触发风控拦截: {reason}"),
            )
            .with_detail(redacted)),
            FetchOutcome::Retryable { reason, .. } | FetchOutcome::TileFailed { reason } => {
                Err(AppError::new(ErrorCode::Network, "测试图源请求失败")
                    .with_detail(format!("{reason} ({redacted})")))
            }
        }
    }
}

fn entry_to_info(entry: &Entry, creds: &CredStore) -> SourceInfo {
    let cred_name = entry.def.auth.as_ref().and_then(|a| a.credential.clone());
    let needs_credential =
        cred_name.is_some() || UrlTemplate::compile(&entry.def.url).is_ok_and(|t| t.needs_key());
    let has_credential = cred_name.as_deref().is_some_and(|n| creds.get(n).is_some());

    SourceInfo {
        id: entry.def.id.clone(),
        name: entry.def.name.clone(),
        group: entry.def.group.clone(),
        kind: entry.def.kind,
        datum: entry.def.datum,
        tms: entry.def.tms,
        zoom: entry.def.zoom,
        tile_size: entry.def.tile_size,
        format: entry.def.format,
        attribution: entry.def.attribution.clone(),
        notice: entry.def.notice.clone(),
        limits: entry.def.limits.clone(),
        builtin: entry.builtin,
        enabled: entry.enabled,
        favorite: entry.favorite,
        overridden: entry.overridden,
        needs_credential,
        credential_name: cred_name,
        has_credential,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_builtin_sources_parse_and_validate() {
        assert!(BUILTIN.len() >= 18);
        for (file, raw) in BUILTIN {
            let def = SourceDef::from_toml_str(raw)
                .unwrap_or_else(|e| panic!("builtin source {file} failed: {e}"));
            assert_ne!(def.id, "");
        }
    }

    #[test]
    fn url_template_renders_all_placeholders_and_legacy_ranges() {
        let mut def = SourceDef::from_toml_str(
            r#"
            id = "legacy-test"
            name = "Legacy"
            url = "https://t{1-4}.example.com/{z}/{x}/{y}/{-y}/{quadkey}.png?tk={key}"
            [auth]
            param = "tk"
            credential = "tianditu"
            "#,
        )
        .expect("parse");
        def.normalize_legacy_ranges();
        assert_eq!(def.subdomains, vec!["1", "2", "3", "4"]);

        let tpl = def.compile_template().expect("compile");
        let mut out = String::new();
        tpl.render(
            TileCoord { z: 3, x: 3, y: 5 },
            &def.subdomains,
            Some("my-tk"),
            &mut out,
        )
        .expect("render");
        // (3 + 5) % 4 = 0 -> "1"; negY = 8 - 1 - 5 = 2; quadkey(3,3,5) = "213"
        assert_eq!(out, "https://t1.example.com/3/3/5/2/213.png?tk=my-tk");
    }

    #[test]
    fn invalid_toml_reports_field_path() {
        let err = SourceDef::from_toml_str(
            r#"
            id = "bad-conc"
            name = "Bad"
            url = "https://example.com/{z}/{x}/{y}.png"
            [limits]
            concurrency = 999
            "#,
        )
        .expect_err("should fail");
        assert_eq!(err.path, "limits.concurrency");
    }
}
