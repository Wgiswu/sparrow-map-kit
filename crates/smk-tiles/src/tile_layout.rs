//! 离线散文件瓦片目录布局抽象、自动识别与统一读取器。
//!
//! 透明兼容国内外 GIS 工具与瓦片下载器常见的 5 类散文件目录结构：
//! - `Zxy`：`{z}/{x}/{y}.{ext}`（标准 XYZ / Slippy Map，如 OSM、谷歌、高德、麻雀工具箱默认结构）
//! - `Zyx`：`{z}/{y}/{x}.{ext}`（行列互换，如天地图 / 部分国产下载器常用导出结构）
//! - `ZxyTms`：`{z}/{x}/{y_tms}.{ext}`（Y 轴自南向北，`y_tms = 2^z - 1 - y`，如 `gdal2tiles`）
//! - `ZyxTms`：`{z}/{y_tms}/{x}.{ext}`（行列互换 + TMS 反向 Y 轴）
//! - `ArcGisExploded`：`L{zz}/R{rrrrrrrr}/C{cccccccc}.{ext}`（ArcGIS Server 散列缓存，支持自动穿透 `_alllayers`）
//!
//! 同时自动容错常见目录/文件前缀（如 `z12/x3370/y1551.png`、`Z12/Y1551/X3370.jpg`）与前导零定宽编号。

use bytes::Bytes;
use serde::{Deserialize, Serialize};
use smk_core::{AppError, Datum, ErrorCode};
use smk_geo::{TileCoord, tile_bounds_lnglat};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// 散文件瓦片目录的坐标与命名布局。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum TileDirLayout {
    /// 标准 XYZ：`{z}/{x}/{y}.{ext}`
    #[default]
    Zxy,
    /// 行列互换 ZYX：`{z}/{y}/{x}.{ext}`
    Zyx,
    /// TMS 反向 XYZ：`{z}/{x}/{y_tms}.{ext}`（Y 轴自南向北）
    ZxyTms,
    /// TMS 反向 ZYX：`{z}/{y_tms}/{x}.{ext}`（Y 轴自南向北）
    ZyxTms,
    /// ArcGIS Server 散列缓存：`L{zz}/R{rrrrrrrr}/C{cccccccc}.{ext}`
    ArcGisExploded,
}

impl TileDirLayout {
    /// 用于前端展示与日志的简短标签。
    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Zxy => "ZXY",
            Self::Zyx => "ZYX",
            Self::ZxyTms => "TMS (ZXY)",
            Self::ZyxTms => "TMS (ZYX)",
            Self::ArcGisExploded => "ArcGIS L/R/C",
        }
    }

    /// 将规范 XYZ 坐标 `(z, x, y)` 转换为磁盘上的 `(二级目录坐标, 文件名坐标)`。
    #[must_use]
    pub fn xyz_to_disk(self, z: u8, x: u32, y: u32) -> Option<(u32, u32)> {
        match self {
            Self::Zxy => Some((x, y)),
            Self::Zyx | Self::ArcGisExploded => Some((y, x)),
            Self::ZxyTms => Some((x, flip_tms_y(z, y)?)),
            Self::ZyxTms => Some((flip_tms_y(z, y)?, x)),
        }
    }

    /// 将磁盘上的 `(二级目录坐标, 文件名坐标)` 还原为规范 XYZ 坐标 `(x, y)`。
    #[must_use]
    pub fn disk_to_xyz(self, z: u8, dir2: u32, file: u32) -> Option<(u32, u32)> {
        match self {
            Self::Zxy => Some((dir2, file)),
            Self::Zyx | Self::ArcGisExploded => Some((file, dir2)),
            Self::ZxyTms => Some((dir2, flip_tms_y(z, file)?)),
            Self::ZyxTms => Some((file, flip_tms_y(z, dir2)?)),
        }
    }

    /// 该布局是否使用十六进制行列号（仅 ArcGIS 散列缓存）。
    #[must_use]
    pub const fn is_arcgis_hex(self) -> bool {
        matches!(self, Self::ArcGisExploded)
    }
}

/// 快速导入前预览结果（供导入弹窗即时展示识别到的结构与推算经纬度范围）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct DirPreviewResult {
    /// 生效的目录结构布局
    pub layout: TileDirLayout,
    /// 自动识别说明
    pub detection_note: String,
    /// 最小级别
    pub min_zoom: Option<u8>,
    /// 最大级别
    pub max_zoom: Option<u8>,
    /// 扫描/抽样到的瓦片数量
    pub sample_tile_count: u64,
    /// 按当前布局推算的 WGS84 范围 `[w, s, e, n]`
    pub bounds: Option<[f64; 4]>,
    /// 检测到的图像格式（`png` / `jpg` / `webp` / `mixed`）
    pub format: Option<String>,
    /// 若存在 `metadata.json` 则带出坐标系
    pub datum: Option<Datum>,
    /// 若存在 `metadata.json` 则带出建议标题
    pub suggested_title: Option<String>,
    /// 歧义或疑似行列颠倒时的友好提示
    pub warning: Option<String>,
}

/// 磁盘目录命名风格（一次探测缓存，读取瓦片时 O(1) 拼装路径）。
#[derive(Debug, Clone)]
struct DirNamingStyle {
    effective_root: PathBuf,
    z_prefix: String,
    z_width: usize,
    dir2_prefix: String,
    dir2_width: usize,
    file_prefix: String,
    file_width: usize,
    hex_coords: bool,
    hex_upper: bool,
}

impl DirNamingStyle {
    fn plain(root: PathBuf) -> Self {
        Self {
            effective_root: root,
            z_prefix: String::new(),
            z_width: 0,
            dir2_prefix: String::new(),
            dir2_width: 0,
            file_prefix: String::new(),
            file_width: 0,
            hex_coords: false,
            hex_upper: false,
        }
    }

    fn arcgis_default(root: PathBuf) -> Self {
        Self {
            effective_root: root,
            z_prefix: "L".to_owned(),
            z_width: 2,
            dir2_prefix: "R".to_owned(),
            dir2_width: 8,
            file_prefix: "C".to_owned(),
            file_width: 8,
            hex_coords: true,
            hex_upper: false,
        }
    }

    fn format_z(&self, z: u8) -> String {
        if self.z_width > 0 {
            format!("{}{:0width$}", self.z_prefix, z, width = self.z_width)
        } else {
            format!("{}{}", self.z_prefix, z)
        }
    }

    fn format_coord(&self, prefix: &str, width: usize, value: u32) -> String {
        if self.hex_coords {
            let w = width.max(8);
            if self.hex_upper {
                format!("{prefix}{value:0w$X}")
            } else {
                format!("{prefix}{value:0w$x}")
            }
        } else if width > 0 {
            format!("{prefix}{value:0width$}")
        } else {
            format!("{prefix}{value}")
        }
    }
}

/// 统一散文件瓦片目录解析与读取器（同时服务于 2D 预览、本地 HTTP/WMTS 与大图/3D 导出）。
#[derive(Debug, Clone)]
pub struct DirTileResolver {
    layout: TileDirLayout,
    preferred_ext: Option<String>,
    style: DirNamingStyle,
}

impl DirTileResolver {
    /// 打开散文件目录并探测其命名风格（O(1) 抽样单个瓦片路径，毫秒级完成）。
    #[must_use]
    pub fn open(root: &Path, preferred_ext: Option<&str>, layout: Option<TileDirLayout>) -> Self {
        let effective_root = resolve_effective_root(root);
        let probed = probe_dir_sample(&effective_root);

        let resolved_layout = layout.unwrap_or_else(|| {
            if let Some(ref p) = probed
                && p.is_arcgis_lrc
            {
                return TileDirLayout::ArcGisExploded;
            }
            TileDirLayout::Zxy
        });

        let style = match probed {
            Some(p) => build_style_from_probe(effective_root, &p, resolved_layout),
            None => {
                if resolved_layout.is_arcgis_hex() {
                    DirNamingStyle::arcgis_default(effective_root)
                } else {
                    DirNamingStyle::plain(effective_root)
                }
            }
        };

        Self {
            layout: resolved_layout,
            preferred_ext: normalize_ext(preferred_ext),
            style,
        }
    }

    /// 当前生效的目录布局。
    #[must_use]
    pub const fn layout(&self) -> TileDirLayout {
        self.layout
    }

    /// 实际瓦片根目录（若为 ArcGIS 缓存根目录，自动指向其下 `_alllayers`）。
    #[must_use]
    pub fn effective_root(&self) -> &Path {
        &self.style.effective_root
    }

    /// 按规范 XYZ 坐标读取单张瓦片字节。
    pub fn read_tile(&self, z: u8, x: u32, y: u32) -> Result<Option<Bytes>, AppError> {
        let Some((dir2_val, file_val)) = self.layout.xyz_to_disk(z, x, y) else {
            return Ok(None);
        };

        let z_name = self.style.format_z(z);
        let dir2_name =
            self.style
                .format_coord(&self.style.dir2_prefix, self.style.dir2_width, dir2_val);
        let file_stem =
            self.style
                .format_coord(&self.style.file_prefix, self.style.file_width, file_val);

        let mut base = self.style.effective_root.join(&z_name).join(&dir2_name);
        if !base.is_dir() {
            // 容错：某些目录高/低级别宽度不完全统一（例如 L08 与 8，或 08 与 8）
            if self.style.z_width > 0 || self.style.dir2_width > 0 {
                let alt_z = format!("{}{}", self.style.z_prefix, z);
                let alt_d2 = self
                    .style
                    .format_coord(&self.style.dir2_prefix, 0, dir2_val);
                let alt_base = self.style.effective_root.join(&alt_z).join(&alt_d2);
                if alt_base.is_dir() {
                    base = alt_base;
                } else {
                    return Ok(None);
                }
            } else {
                return Ok(None);
            }
        }

        let mut candidates: [&str; 4] = ["jpg", "png", "webp", "jpeg"];
        if let Some(ref pref) = self.preferred_ext
            && let Some(pos) = candidates.iter().position(|&c| c == pref.as_str())
        {
            candidates.swap(0, pos);
        }

        for ext in candidates {
            let file = base.join(format!("{file_stem}.{ext}"));
            if file.is_file() {
                let bytes = std::fs::read(&file).map_err(|e| {
                    AppError::new(ErrorCode::Io, "读取离线瓦片文件失败").with_detail(e.to_string())
                })?;
                return Ok(Some(Bytes::from(bytes)));
            }
        }

        // 若定宽文件名未命中，尝试一次无补零回退（如某些手工导出仅对小坐标补零）
        if !self.style.hex_coords && self.style.file_width > 0 {
            let alt_stem = format!("{}{}", self.style.file_prefix, file_val);
            for ext in candidates {
                let file = base.join(format!("{alt_stem}.{ext}"));
                if file.is_file() {
                    let bytes = std::fs::read(&file).map_err(|e| {
                        AppError::new(ErrorCode::Io, "读取离线瓦片文件失败")
                            .with_detail(e.to_string())
                    })?;
                    return Ok(Some(Bytes::from(bytes)));
                }
            }
        }

        Ok(None)
    }

    /// 列出目录中实际包含瓦片的缩放级别（升序）。
    pub fn zooms(&self) -> Result<Vec<u8>, AppError> {
        let mut set = BTreeSet::new();
        let Ok(entries) = std::fs::read_dir(&self.style.effective_root) else {
            return Ok(Vec::new());
        };
        for ent in entries.flatten() {
            let path = ent.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = ent.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let Some((z, _, _)) = parse_z_dir_name(&name) else {
                continue;
            };
            if zoom_dir_has_any_tile(&path, self.layout.is_arcgis_hex()) {
                set.insert(z);
            }
        }
        Ok(set.into_iter().collect())
    }

    /// 返回指定级别实际存在瓦片的规范 XYZ 外包框 `(x0, y0, x1, y1)`。
    pub fn tile_bbox(&self, z: u8) -> Result<Option<(u32, u32, u32, u32)>, AppError> {
        let Some(z_dir) = self.find_zoom_dir(z) else {
            return Ok(None);
        };
        let is_hex = self.layout.is_arcgis_hex();
        let mut bbox: Option<(u32, u32, u32, u32)> = None;
        let entries = std::fs::read_dir(&z_dir).map_err(|e| {
            AppError::new(ErrorCode::Io, "读取瓦片级别目录失败").with_detail(e.to_string())
        })?;
        for d2_ent in entries.flatten() {
            let d2_path = d2_ent.path();
            if !d2_path.is_dir() {
                continue;
            }
            let Some(d2_name) = d2_ent.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let Some(d2) = parse_coord_token(&d2_name, is_hex) else {
                continue;
            };
            let Ok(f_entries) = std::fs::read_dir(&d2_path) else {
                continue;
            };
            for f_ent in f_entries.flatten() {
                let fp = f_ent.path();
                if normalize_ext(fp.extension().and_then(|e| e.to_str())).is_none() {
                    continue;
                }
                let Some(stem) = fp.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let Some(fc) = parse_coord_token(stem, is_hex) else {
                    continue;
                };
                let Some((x, y)) = self.layout.disk_to_xyz(z, d2.value, fc.value) else {
                    continue;
                };
                bbox = Some(match bbox {
                    None => (x, y, x, y),
                    Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
                });
            }
        }
        Ok(bbox)
    }

    fn find_zoom_dir(&self, target_z: u8) -> Option<PathBuf> {
        let direct = self
            .style
            .effective_root
            .join(self.style.format_z(target_z));
        if direct.is_dir() {
            return Some(direct);
        }
        let entries = std::fs::read_dir(&self.style.effective_root).ok()?;
        for ent in entries.flatten() {
            let path = ent.path();
            if !path.is_dir() {
                continue;
            }
            if let Some(name) = ent.file_name().to_str()
                && let Some((z, _, _)) = parse_z_dir_name(name)
                && z == target_z
            {
                return Some(path);
            }
        }
        None
    }
}

/// 完整目录扫描结果（用于正式纳管入库）。
pub struct FullDirScan {
    /// 生效的布局
    pub layout: TileDirLayout,
    /// 自动识别说明
    pub detection_note: String,
    /// 扫描到的瓦片总字节数
    pub total_bytes: u64,
    /// 扫描到的瓦片总数
    pub tile_count: u64,
    /// 缩放级别升序集合
    pub zooms: BTreeSet<u8>,
    /// 图像格式集合
    pub formats: BTreeSet<&'static str>,
    /// 按规范 XYZ 推算的外包框 `[w, s, e, n]`
    pub bounds: Option<[f64; 4]>,
    /// 歧义提示（若有）
    pub warning: Option<String>,
}

/// 快速预览瓦片目录结构与推算地理范围（抽样扫描，毫秒级响应，不修改磁盘）。
pub fn preview_tile_directory(
    root: &Path,
    override_layout: Option<TileDirLayout>,
) -> Result<DirPreviewResult, AppError> {
    if !root.is_dir() {
        return Err(AppError::new(ErrorCode::NotFound, "指定的瓦片目录不存在"));
    }

    let sidecar_meta: Option<crate::dir_store::DirectoryMetadata> =
        std::fs::read_to_string(root.join("metadata.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok());
    let has_tms_marker = has_tms_metadata_marker(root);

    let effective_root = resolve_effective_root(root);
    let probed = probe_dir_sample(&effective_root).ok_or_else(|| {
        AppError::new(
            ErrorCode::InvalidArgument,
            "未在该目录下找到支持的瓦片文件（支持 {z}/{x}/{y}、{z}/{y}/{x}、TMS 及 ArcGIS L/R/C 结构）",
        )
    })?;

    // 收集所有有效级别目录并快速抽样最高级别的范围用于布局识别与范围推算
    let mut zoom_dirs: Vec<(u8, PathBuf)> = Vec::new();
    let entries = std::fs::read_dir(&effective_root)
        .map_err(|e| AppError::new(ErrorCode::Io, "读取瓦片目录失败").with_detail(e.to_string()))?;
    for ent in entries.flatten() {
        let path = ent.path();
        if !path.is_dir() {
            continue;
        }
        if let Some(name) = ent.file_name().to_str()
            && let Some((z, _, _)) = parse_z_dir_name(name)
        {
            zoom_dirs.push((z, path));
        }
    }
    zoom_dirs.sort_by_key(|(z, _)| *z);

    let is_hex = override_layout.map_or(probed.is_arcgis_lrc, TileDirLayout::is_arcgis_hex);
    let mut active_zooms: Vec<u8> = Vec::new();
    let mut formats = BTreeSet::<&'static str>::new();
    let mut sample_tiles: u64 = 0;
    let mut highest_raw_bbox: Option<(u8, (u32, u32, u32, u32))> = None;

    for (z, z_path) in &zoom_dirs {
        if let Some(sample) = sample_zoom_dir_bbox(z_path, is_hex) {
            active_zooms.push(*z);
            sample_tiles = sample_tiles.saturating_add(sample.count);
            for f in sample.formats {
                formats.insert(f);
            }
            highest_raw_bbox = Some((*z, sample.raw_bbox));
        }
    }

    if active_zooms.is_empty() {
        return Err(AppError::new(
            ErrorCode::InvalidArgument,
            "未在该目录下找到有效的 png/jpg/webp 瓦片文件",
        ));
    }

    let (layout, detection_note, warning) =
        decide_layout(override_layout, &probed, has_tms_marker, highest_raw_bbox);

    let bounds = highest_raw_bbox
        .and_then(|(z, (d2_min, f_min, d2_max, f_max))| {
            raw_bbox_to_wgs84(layout, z, d2_min, f_min, d2_max, f_max)
        })
        .or_else(|| {
            if override_layout.is_none() {
                sidecar_meta.as_ref().and_then(|m| m.bounds)
            } else {
                None
            }
        });

    let format = match formats.len() {
        0 => sidecar_meta.as_ref().map(|m| m.format.clone()),
        1 => formats.first().map(|s| (*s).to_owned()),
        _ => Some("mixed".to_owned()),
    };

    let datum = sidecar_meta
        .as_ref()
        .and_then(|m| parse_datum_label(&m.datum));
    let suggested_title = sidecar_meta
        .as_ref()
        .map(|m| m.name.trim().to_owned())
        .filter(|s| !s.is_empty());

    Ok(DirPreviewResult {
        layout,
        detection_note,
        min_zoom: active_zooms.first().copied(),
        max_zoom: active_zooms.last().copied(),
        sample_tile_count: sample_tiles,
        bounds,
        format,
        datum,
        suggested_title,
        warning,
    })
}

/// 完整扫描散文件瓦片目录（统计全部字节、瓦片数、级别与规范 XYZ 外包框）。
pub fn scan_tile_directory_full(
    root: &Path,
    override_layout: Option<TileDirLayout>,
) -> Result<FullDirScan, AppError> {
    if !root.is_dir() {
        return Err(AppError::new(ErrorCode::NotFound, "指定的瓦片目录不存在"));
    }

    let has_tms_marker = has_tms_metadata_marker(root);
    let effective_root = resolve_effective_root(root);
    let probed = probe_dir_sample(&effective_root).ok_or_else(|| {
        AppError::new(
            ErrorCode::InvalidArgument,
            "未在该目录下找到支持的瓦片文件（支持 {z}/{x}/{y}、{z}/{y}/{x}、TMS 及 ArcGIS L/R/C 结构）",
        )
    })?;

    let is_hex = override_layout.map_or(probed.is_arcgis_lrc, TileDirLayout::is_arcgis_hex);

    let mut zooms = BTreeSet::<u8>::new();
    let mut formats = BTreeSet::<&'static str>::new();
    let mut total_bytes: u64 = 0;
    let mut tile_count: u64 = 0;
    let mut per_zoom_raw_bbox: BTreeMap<u8, (u32, u32, u32, u32)> = BTreeMap::new();

    let entries = std::fs::read_dir(&effective_root)
        .map_err(|e| AppError::new(ErrorCode::Io, "读取瓦片目录失败").with_detail(e.to_string()))?;

    for z_ent in entries.flatten() {
        let z_path = z_ent.path();
        if !z_path.is_dir() {
            continue;
        }
        let Some(z_name) = z_ent.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Some((z, _, _)) = parse_z_dir_name(&z_name) else {
            continue;
        };

        let Ok(d2_entries) = std::fs::read_dir(&z_path) else {
            continue;
        };
        for d2_ent in d2_entries.flatten() {
            let d2_path = d2_ent.path();
            if !d2_path.is_dir() {
                continue;
            }
            let Some(d2_name) = d2_ent.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let Some(d2) = parse_coord_token(&d2_name, is_hex) else {
                continue;
            };

            let Ok(f_entries) = std::fs::read_dir(&d2_path) else {
                continue;
            };
            for f_ent in f_entries.flatten() {
                let fp = f_ent.path();
                let Some(ext) = fp.extension().and_then(|e| e.to_str()) else {
                    continue;
                };
                let Some(fmt) = normalize_ext_static(ext) else {
                    continue;
                };
                let Some(stem) = fp.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let Some(fc) = parse_coord_token(stem, is_hex) else {
                    continue;
                };
                if let Ok(md) = f_ent.metadata()
                    && md.is_file()
                {
                    total_bytes = total_bytes.saturating_add(md.len());
                    tile_count = tile_count.saturating_add(1);
                    zooms.insert(z);
                    formats.insert(fmt);
                    per_zoom_raw_bbox
                        .entry(z)
                        .and_modify(|(a0, b0, a1, b1)| {
                            *a0 = (*a0).min(d2.value);
                            *b0 = (*b0).min(fc.value);
                            *a1 = (*a1).max(d2.value);
                            *b1 = (*b1).max(fc.value);
                        })
                        .or_insert((d2.value, fc.value, d2.value, fc.value));
                }
            }
        }
    }

    if tile_count == 0 {
        return Err(AppError::new(
            ErrorCode::InvalidArgument,
            "未在该目录下找到有效的 png/jpg/webp 瓦片文件",
        ));
    }

    let highest_raw = per_zoom_raw_bbox.iter().next_back().map(|(&z, &b)| (z, b));
    let (layout, detection_note, warning) =
        decide_layout(override_layout, &probed, has_tms_marker, highest_raw);

    let bounds =
        highest_raw.and_then(|(z, (a0, b0, a1, b1))| raw_bbox_to_wgs84(layout, z, a0, b0, a1, b1));

    Ok(FullDirScan {
        layout,
        detection_note,
        total_bytes,
        tile_count,
        zooms,
        formats,
        bounds,
        warning,
    })
}

// ── 内部探测、解析与坐标映射工具 ──────────────────────────────────────────

#[derive(Debug, Clone)]
struct ParsedCoord {
    value: u32,
    prefix: String,
    width: usize,
    hex_upper: bool,
}

#[derive(Debug, Clone)]
struct DirProbe {
    z_prefix: String,
    z_width: usize,
    dir2_prefix: String,
    dir2_width: usize,
    file_prefix: String,
    file_width: usize,
    is_arcgis_lrc: bool,
    hex_upper: bool,
}

fn flip_tms_y(z: u8, y: u32) -> Option<u32> {
    let n = 1u32.checked_shl(u32::from(z))?;
    let max_y = n.checked_sub(1)?;
    max_y.checked_sub(y)
}

fn normalize_ext_static(ext: &str) -> Option<&'static str> {
    match ext.to_ascii_lowercase().as_str() {
        "png" => Some("png"),
        "jpg" | "jpeg" => Some("jpg"),
        "webp" => Some("webp"),
        _ => None,
    }
}

fn normalize_ext(fmt: Option<&str>) -> Option<String> {
    normalize_ext_static(fmt?).map(str::to_owned)
}

fn parse_datum_label(s: &str) -> Option<Datum> {
    match s.trim().to_ascii_uppercase().as_str() {
        "WGS84" => Some(Datum::Wgs84),
        "GCJ02" | "GCJ-02" => Some(Datum::Gcj02),
        "BD09" | "BD-09" => Some(Datum::Bd09),
        "CGCS2000" => Some(Datum::Cgcs2000),
        _ => None,
    }
}

/// 若用户选择了 ArcGIS 缓存父目录（含 `_alllayers` 子目录），自动穿透到 `_alllayers`。
fn resolve_effective_root(root: &Path) -> PathBuf {
    if has_direct_zoom_dir(root) {
        return root.to_path_buf();
    }
    let alllayers = root.join("_alllayers");
    if alllayers.is_dir() && has_direct_zoom_dir(&alllayers) {
        return alllayers;
    }
    root.to_path_buf()
}

fn has_direct_zoom_dir(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for ent in entries.flatten() {
        if ent.path().is_dir()
            && let Some(name) = ent.file_name().to_str()
            && parse_z_dir_name(name).is_some()
        {
            return true;
        }
    }
    false
}

fn has_tms_metadata_marker(root: &Path) -> bool {
    if root.join("tilemapresource.xml").is_file() {
        return true;
    }
    if let Ok(txt) = std::fs::read_to_string(root.join("metadata.json"))
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&txt)
        && val
            .get("scheme")
            .and_then(|v| v.as_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("tms"))
    {
        return true;
    }
    false
}

/// 解析缩放级别目录名：支持 `"12"`、`"08"`、`"z12"`、`"Z12"`、`"L08"`、`"l08"`。
fn parse_z_dir_name(name: &str) -> Option<(u8, String, usize)> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (prefix, digits) = if let Some(first) = trimmed.chars().next()
        && matches!(first, 'z' | 'Z' | 'l' | 'L')
    {
        (first.to_string(), &trimmed[1..])
    } else {
        (String::new(), trimmed)
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let z = digits.parse::<u8>().ok()?;
    if z > 22 {
        return None;
    }
    let width = if (prefix.eq_ignore_ascii_case("l") && digits.len() >= 2)
        || (digits.len() >= 2 && digits.starts_with('0'))
    {
        digits.len()
    } else {
        0
    };
    Some((z, prefix, width))
}

/// 解析二级目录名或瓦片文件名（不含扩展名），支持纯十进制、前缀（`x/y/r/c`）、前导零与 ArcGIS 十六进制 `R/C`。
fn parse_coord_token(token: &str, arcgis_hex: bool) -> Option<ParsedCoord> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (prefix, rest) = if let Some(first) = trimmed.chars().next()
        && matches!(first, 'x' | 'X' | 'y' | 'Y' | 'r' | 'R' | 'c' | 'C')
    {
        (first.to_string(), &trimmed[1..])
    } else {
        (String::new(), trimmed)
    };
    if rest.is_empty() {
        return None;
    }

    if arcgis_hex {
        if !rest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let value = u32::from_str_radix(rest, 16).ok()?;
        let hex_upper = rest.bytes().any(|b| b.is_ascii_uppercase());
        return Some(ParsedCoord {
            value,
            prefix,
            width: rest.len(),
            hex_upper,
        });
    }

    if !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let value = rest.parse::<u32>().ok()?;
    let width = if rest.len() >= 2 && rest.starts_with('0') {
        rest.len()
    } else {
        0
    };
    Some(ParsedCoord {
        value,
        prefix,
        width,
        hex_upper: false,
    })
}

/// 探测目录下第一个有效瓦片样本，推断前缀、补零宽度与是否为 ArcGIS `L/R/C` 十六进制结构。
fn probe_dir_sample(effective_root: &Path) -> Option<DirProbe> {
    let z_entries = std::fs::read_dir(effective_root).ok()?;
    let mut z_candidates: Vec<(u8, String, usize, PathBuf)> = Vec::new();
    for ent in z_entries.flatten() {
        let p = ent.path();
        if !p.is_dir() {
            continue;
        }
        if let Some(name) = ent.file_name().to_str()
            && let Some((z, prefix, width)) = parse_z_dir_name(name)
        {
            z_candidates.push((z, prefix, width, p));
        }
    }
    // 优先检查较高级别目录，也记录低级别是否存在补零宽度（如 `08` vs `12`）
    z_candidates.sort_by_key(|(z, _, _, _)| *z);
    let any_z_width = z_candidates
        .iter()
        .find_map(|(_, _, w, _)| (*w > 0).then_some(*w))
        .unwrap_or(0);

    for (_z, z_prefix, z_width, z_path) in z_candidates.into_iter().rev() {
        let Ok(d2_entries) = std::fs::read_dir(&z_path) else {
            continue;
        };
        for d2_ent in d2_entries.flatten() {
            let d2_path = d2_ent.path();
            if !d2_path.is_dir() {
                continue;
            }
            let Some(d2_name) = d2_ent.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let looks_arcgis_d2 =
                z_prefix.eq_ignore_ascii_case("l") && d2_name.starts_with(['R', 'r']);
            let Some(d2) = parse_coord_token(&d2_name, looks_arcgis_d2) else {
                continue;
            };
            let Ok(f_entries) = std::fs::read_dir(&d2_path) else {
                continue;
            };
            for f_ent in f_entries.flatten() {
                let fp = f_ent.path();
                if normalize_ext_static(fp.extension().and_then(|e| e.to_str()).unwrap_or(""))
                    .is_none()
                {
                    continue;
                }
                let Some(stem) = fp.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let is_arcgis_lrc = looks_arcgis_d2 && stem.starts_with(['C', 'c']);
                let Some(fc) = parse_coord_token(stem, is_arcgis_lrc) else {
                    continue;
                };
                if f_ent.metadata().is_ok_and(|m| m.is_file()) {
                    return Some(DirProbe {
                        z_prefix,
                        z_width: z_width.max(any_z_width),
                        dir2_prefix: d2.prefix,
                        dir2_width: d2.width,
                        file_prefix: fc.prefix,
                        file_width: fc.width,
                        is_arcgis_lrc,
                        hex_upper: d2.hex_upper || fc.hex_upper,
                    });
                }
            }
        }
    }
    None
}

fn build_style_from_probe(
    effective_root: PathBuf,
    probe: &DirProbe,
    layout: TileDirLayout,
) -> DirNamingStyle {
    if layout.is_arcgis_hex() {
        let mut s = DirNamingStyle::arcgis_default(effective_root);
        if !probe.z_prefix.is_empty() {
            s.z_prefix.clone_from(&probe.z_prefix);
        }
        if probe.z_width > 0 {
            s.z_width = probe.z_width;
        }
        if !probe.dir2_prefix.is_empty() {
            s.dir2_prefix.clone_from(&probe.dir2_prefix);
        }
        if probe.dir2_width > 0 {
            s.dir2_width = probe.dir2_width;
        }
        if !probe.file_prefix.is_empty() {
            s.file_prefix.clone_from(&probe.file_prefix);
        }
        if probe.file_width > 0 {
            s.file_width = probe.file_width;
        }
        s.hex_upper = probe.hex_upper;
        return s;
    }

    DirNamingStyle {
        effective_root,
        z_prefix: probe.z_prefix.clone(),
        z_width: probe.z_width,
        dir2_prefix: probe.dir2_prefix.clone(),
        dir2_width: probe.dir2_width,
        file_prefix: probe.file_prefix.clone(),
        file_width: probe.file_width,
        hex_coords: false,
        hex_upper: false,
    }
}

fn zoom_dir_has_any_tile(z_dir: &Path, is_hex: bool) -> bool {
    let Ok(d2_entries) = std::fs::read_dir(z_dir) else {
        return false;
    };
    for d2_ent in d2_entries.flatten() {
        let d2_path = d2_ent.path();
        if !d2_path.is_dir() {
            continue;
        }
        let d2_os = d2_ent.file_name();
        let Some(d2_name) = d2_os.to_str() else {
            continue;
        };
        if parse_coord_token(d2_name, is_hex).is_none() {
            continue;
        }
        if let Ok(f_entries) = std::fs::read_dir(&d2_path) {
            for f_ent in f_entries.flatten() {
                let fp = f_ent.path();
                if normalize_ext_static(fp.extension().and_then(|e| e.to_str()).unwrap_or(""))
                    .is_some()
                    && let Some(stem) = fp.file_stem().and_then(|s| s.to_str())
                    && parse_coord_token(stem, is_hex).is_some()
                {
                    return true;
                }
            }
        }
    }
    false
}

struct ZoomSample {
    raw_bbox: (u32, u32, u32, u32),
    count: u64,
    formats: BTreeSet<&'static str>,
}

/// 快速抽样单个级别目录的原始 `(dir2_min, file_min, dir2_max, file_max)`，兼顾超大规模目录的响应速度。
fn sample_zoom_dir_bbox(z_dir: &Path, is_hex: bool) -> Option<ZoomSample> {
    let entries = std::fs::read_dir(z_dir).ok()?;
    let mut dirs: Vec<(u32, PathBuf)> = Vec::new();
    for ent in entries.flatten() {
        let p = ent.path();
        if !p.is_dir() {
            continue;
        }
        if let Some(name) = ent.file_name().to_str()
            && let Some(c) = parse_coord_token(name, is_hex)
        {
            dirs.push((c.value, p));
        }
    }
    if dirs.is_empty() {
        return None;
    }
    dirs.sort_by_key(|(v, _)| *v);

    // 若二级目录数超过 96，均匀抽样首尾与中间目录（既保留准确边界，又保证百万瓦片目录毫秒级响应）
    let sample_indices: Vec<usize> = if dirs.len() <= 96 {
        (0..dirs.len()).collect()
    } else {
        let mut idxs = BTreeSet::new();
        for i in 0..8 {
            idxs.insert(i);
            idxs.insert(dirs.len() - 1 - i);
        }
        let step = (dirs.len() / 32).max(1);
        for i in (0..dirs.len()).step_by(step) {
            idxs.insert(i);
        }
        idxs.into_iter().collect()
    };

    let mut bbox: Option<(u32, u32, u32, u32)> = None;
    let mut count: u64 = 0;
    let mut fmts = BTreeSet::new();

    for idx in sample_indices {
        let (d2_val, ref d2_path) = dirs[idx];
        let Ok(f_entries) = std::fs::read_dir(d2_path) else {
            continue;
        };
        for f_ent in f_entries.flatten() {
            let fp = f_ent.path();
            let Some(ext) = fp.extension().and_then(|e| e.to_str()) else {
                continue;
            };
            let Some(fmt) = normalize_ext_static(ext) else {
                continue;
            };
            let Some(stem) = fp.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Some(fc) = parse_coord_token(stem, is_hex) else {
                continue;
            };
            count = count.saturating_add(1);
            fmts.insert(fmt);
            bbox = Some(match bbox {
                None => (d2_val, fc.value, d2_val, fc.value),
                Some((a0, b0, a1, b1)) => (
                    a0.min(d2_val),
                    b0.min(fc.value),
                    a1.max(d2_val),
                    b1.max(fc.value),
                ),
            });
        }
    }

    bbox.map(|raw_bbox| ZoomSample {
        raw_bbox,
        count,
        formats: fmts,
    })
}

fn raw_bbox_to_wgs84(
    layout: TileDirLayout,
    z: u8,
    a0: u32,
    b0: u32,
    a1: u32,
    b1: u32,
) -> Option<[f64; 4]> {
    let (x_a, y_a) = layout.disk_to_xyz(z, a0, b0)?;
    let (x_b, y_b) = layout.disk_to_xyz(z, a1, b1)?;
    let x0 = x_a.min(x_b);
    let x1 = x_a.max(x_b);
    let y0 = y_a.min(y_b);
    let y1 = y_a.max(y_b);
    let nw = tile_bounds_lnglat(TileCoord { z, x: x0, y: y0 });
    let se = tile_bounds_lnglat(TileCoord { z, x: x1, y: y1 });
    Some([nw[0], se[1], se[2], nw[3]])
}

fn is_extreme_southern_ocean(b: [f64; 4]) -> bool {
    // 整个数据集完全落在南纬 55° 以南（南极洲 / 南冰洋），大概率是北半球东亚数据的 ZYX 行列颠倒
    b[3] < -55.0
}

fn is_populated_northern_band(b: [f64; 4]) -> bool {
    b[1] >= 0.0 && b[3] <= 75.0 && (b[2] - b[0]) < 120.0
}

fn is_china_east_asia(b: [f64; 4]) -> bool {
    b[0] >= 65.0 && b[2] <= 150.0 && b[1] >= 10.0 && b[3] <= 60.0
}

fn decide_layout(
    override_layout: Option<TileDirLayout>,
    probe: &DirProbe,
    has_tms_marker: bool,
    highest_raw: Option<(u8, (u32, u32, u32, u32))>,
) -> (TileDirLayout, String, Option<String>) {
    if let Some(chosen) = override_layout {
        let warn = highest_raw.and_then(|(z, (a0, b0, a1, b1))| {
            let b = raw_bbox_to_wgs84(chosen, z, a0, b0, a1, b1)?;
            if z >= 4 && is_extreme_southern_ocean(b) {
                Some("当前布局推算的经纬度完全位于南纬 55° 以南（南极海域），请确认是否需要切换 ZXY / ZYX 或 TMS".to_owned())
            } else {
                None
            }
        });
        return (
            chosen,
            format!("已手动指定布局：{}", chosen.short_label()),
            warn,
        );
    }

    // 1. 强信号：ArcGIS Server L/R/C 散列缓存
    if probe.is_arcgis_lrc {
        return (
            TileDirLayout::ArcGisExploded,
            "自动识别为 ArcGIS 散列缓存（L/R/C 十六进制行列）".to_owned(),
            None,
        );
    }

    // 2. 强信号：二级目录与文件名显式带有 y/x 或 r/c 前缀
    let d2_is_y =
        probe.dir2_prefix.eq_ignore_ascii_case("y") || probe.dir2_prefix.eq_ignore_ascii_case("r");
    let f_is_x =
        probe.file_prefix.eq_ignore_ascii_case("x") || probe.file_prefix.eq_ignore_ascii_case("c");
    if d2_is_y && f_is_x {
        let lay = if has_tms_marker {
            TileDirLayout::ZyxTms
        } else {
            TileDirLayout::Zyx
        };
        return (
            lay,
            format!("根据目录/文件前缀自动识别为 {}", lay.short_label()),
            None,
        );
    }

    // 3. 强信号：tilemapresource.xml 或 metadata.json (scheme=tms)
    if has_tms_marker {
        return (
            TileDirLayout::ZxyTms,
            "检测到 TMS 元数据标记（tilemapresource.xml / scheme=tms），Y 轴自南向北".to_owned(),
            None,
        );
    }

    // 4. 纯数字坐标启发式识别（仅在 ZXY 明显落入南极海域而 ZYX/ZyxTms 落在北半球陆地时自动切换）
    if let Some((z, (a0, b0, a1, b1))) = highest_raw
        && z >= 4
        && let Some(b_zxy) = raw_bbox_to_wgs84(TileDirLayout::Zxy, z, a0, b0, a1, b1)
    {
        if is_extreme_southern_ocean(b_zxy) {
            if let Some(b_zyx) = raw_bbox_to_wgs84(TileDirLayout::Zyx, z, a0, b0, a1, b1)
                && is_populated_northern_band(b_zyx)
            {
                return (
                    TileDirLayout::Zyx,
                    "按瓦片行列范围自动识别为 {z}/{y}/{x}（ZYX 行列互换）".to_owned(),
                    Some(
                        "已自动纠正为 ZYX 布局；如推算经纬度与实际位置不符，请在上方下拉切换。"
                            .to_owned(),
                    ),
                );
            }
            if let Some(b_zyx_tms) = raw_bbox_to_wgs84(TileDirLayout::ZyxTms, z, a0, b0, a1, b1)
                && is_populated_northern_band(b_zyx_tms)
            {
                return (
                    TileDirLayout::ZyxTms,
                    "按瓦片行列范围自动识别为 {z}/{y_tms}/{x}（ZYX + TMS 反向）".to_owned(),
                    Some("已自动纠正为 TMS (ZYX) 布局；如推算经纬度与实际位置不符，请在上方下拉切换。".to_owned()),
                );
            }
        }

        // 若 ZXY 落在南半球中纬度且翻转为 TMS 后恰好位于国内/东亚，保留默认 ZXY 但给出友好提醒（避免误伤澳大利亚数据）
        if b_zxy[3] < -10.0
            && let Some(b_tms) = raw_bbox_to_wgs84(TileDirLayout::ZxyTms, z, a0, b0, a1, b1)
            && is_china_east_asia(b_tms)
        {
            return (
                TileDirLayout::Zxy,
                "默认按标准 {z}/{x}/{y}（ZXY）解析".to_owned(),
                Some("提示：当前按 ZXY 推算位于南半球；若该目录来自国内且由 gdal2tiles 等 TMS 工具导出，请切换为「TMS 反向 {z}/{x}/{y}」。".to_owned()),
            );
        }
    }

    (
        TileDirLayout::Zxy,
        "按标准 {z}/{x}/{y}（ZXY）解析".to_owned(),
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_dummy_tile(path: &Path, payload: &[u8]) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("mkdir");
        }
        std::fs::write(path, payload).expect("write");
    }

    #[test]
    fn supports_zxy_zyx_tms_zyxtms_and_arcgis_exploded_layouts() {
        // 北京海淀附近 z=12 规范 XYZ 坐标：x = 3370 (0x0d2a), y = 1551 (0x060f)
        // TMS y = 4095 - 1551 = 2544
        let z = 12u8;
        let x = 3370u32;
        let y = 1551u32;
        let y_tms = 2544u32;

        // 1. ZXY
        let tmp_zxy = tempfile::tempdir().expect("tmp");
        write_dummy_tile(&tmp_zxy.path().join("12/3370/1551.png"), b"zxy-tile");
        let p_zxy = preview_tile_directory(tmp_zxy.path(), None).expect("preview zxy");
        assert_eq!(p_zxy.layout, TileDirLayout::Zxy);
        let b = p_zxy.bounds.expect("bounds");
        assert!((115.0..118.0).contains(&b[0]) && (39.0..41.0).contains(&b[1]));
        let r_zxy = DirTileResolver::open(tmp_zxy.path(), Some("png"), Some(p_zxy.layout));
        assert_eq!(
            r_zxy.read_tile(z, x, y).expect("read").as_deref(),
            Some(&b"zxy-tile"[..])
        );

        // 2. ZYX（国内瓦片纯数字目录自动识别）
        let tmp_zyx = tempfile::tempdir().expect("tmp");
        write_dummy_tile(&tmp_zyx.path().join("12/1551/3370.jpg"), b"zyx-tile");
        let p_zyx = preview_tile_directory(tmp_zyx.path(), None).expect("preview zyx");
        assert_eq!(p_zyx.layout, TileDirLayout::Zyx);
        let b = p_zyx.bounds.expect("bounds");
        assert!((115.0..118.0).contains(&b[0]) && (39.0..41.0).contains(&b[1]));
        let r_zyx = DirTileResolver::open(tmp_zyx.path(), Some("jpg"), Some(p_zyx.layout));
        assert_eq!(
            r_zyx.read_tile(z, x, y).expect("read").as_deref(),
            Some(&b"zyx-tile"[..])
        );
        assert_eq!(r_zyx.tile_bbox(z).expect("bbox"), Some((x, y, x, y)));

        // 3. ZXY-TMS（带 tilemapresource.xml 自动识别）
        let tmp_tms = tempfile::tempdir().expect("tmp");
        std::fs::write(tmp_tms.path().join("tilemapresource.xml"), "<TileMap/>").expect("xml");
        write_dummy_tile(
            &tmp_tms.path().join(format!("12/{x}/{y_tms}.png")),
            b"tms-tile",
        );
        let p_tms = preview_tile_directory(tmp_tms.path(), None).expect("preview tms");
        assert_eq!(p_tms.layout, TileDirLayout::ZxyTms);
        let r_tms = DirTileResolver::open(tmp_tms.path(), Some("png"), Some(p_tms.layout));
        assert_eq!(
            r_tms.read_tile(z, x, y).expect("read").as_deref(),
            Some(&b"tms-tile"[..])
        );
        assert_eq!(r_tms.tile_bbox(z).expect("bbox"), Some((x, y, x, y)));

        // 4. ZYX-TMS（纯数字自动识别）
        let tmp_zyxtms = tempfile::tempdir().expect("tmp");
        write_dummy_tile(
            &tmp_zyxtms.path().join(format!("12/{y_tms}/{x}.png")),
            b"zyxtms-tile",
        );
        let p_zt = preview_tile_directory(tmp_zyxtms.path(), None).expect("preview zyxtms");
        assert_eq!(p_zt.layout, TileDirLayout::ZyxTms);
        let r_zt = DirTileResolver::open(tmp_zyxtms.path(), Some("png"), Some(p_zt.layout));
        assert_eq!(
            r_zt.read_tile(z, x, y).expect("read").as_deref(),
            Some(&b"zyxtms-tile"[..])
        );

        // 5. ArcGIS Server Exploded Cache（含 _alllayers 自动穿透）
        let tmp_arc = tempfile::tempdir().expect("tmp");
        write_dummy_tile(
            &tmp_arc
                .path()
                .join("_alllayers/L12/R0000060f/C00000d2a.png"),
            b"arcgis-tile",
        );
        let p_arc = preview_tile_directory(tmp_arc.path(), None).expect("preview arcgis");
        assert_eq!(p_arc.layout, TileDirLayout::ArcGisExploded);
        let b = p_arc.bounds.expect("bounds");
        assert!((115.0..118.0).contains(&b[0]) && (39.0..41.0).contains(&b[1]));
        let r_arc = DirTileResolver::open(tmp_arc.path(), Some("png"), Some(p_arc.layout));
        assert_eq!(
            r_arc.read_tile(z, x, y).expect("read").as_deref(),
            Some(&b"arcgis-tile"[..])
        );
        assert_eq!(r_arc.zooms().expect("zooms"), vec![12]);
        assert_eq!(r_arc.tile_bbox(z).expect("bbox"), Some((x, y, x, y)));
    }

    #[test]
    fn supports_prefixed_and_zero_padded_directory_names() {
        let tmp = tempfile::tempdir().expect("tmp");
        write_dummy_tile(&tmp.path().join("z08/y0097/x0210.png"), b"prefixed-zyx");
        let prev = preview_tile_directory(tmp.path(), None).expect("preview");
        assert_eq!(prev.layout, TileDirLayout::Zyx);
        let resolver = DirTileResolver::open(tmp.path(), Some("png"), Some(prev.layout));
        assert_eq!(
            resolver.read_tile(8, 210, 97).expect("read").as_deref(),
            Some(&b"prefixed-zyx"[..])
        );
    }

    #[test]
    fn does_not_misclassify_australia_or_global_zxy_as_zyx() {
        // 澳大利亚悉尼附近 z=10: x=942, y=614（ZXY 正常位于南纬 33°，不应误判为 ZYX）
        let tmp_au = tempfile::tempdir().expect("tmp");
        write_dummy_tile(&tmp_au.path().join("10/942/614.png"), b"sydney");
        let prev = preview_tile_directory(tmp_au.path(), None).expect("preview au");
        assert_eq!(prev.layout, TileDirLayout::Zxy);
    }
}
