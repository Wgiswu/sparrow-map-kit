//! 导出用统一离线瓦片数据源（透明兼容 MBTiles 与 `{z}/{x}/{y}.{ext}` 散文件目录）。

use bytes::Bytes;
use smk_core::{AppError, ErrorCode};
use smk_geo::AreaSpec;
use smk_store::{MbtilesMode, MbtilesReader, open_mbtiles_reader};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// 离线瓦片数据源（单线程顺序或加锁按需读取）。
pub enum TileDataSource {
    /// MBTiles SQLite 文件
    Mbtiles(MbtilesReader),
    /// `{z}/{x}/{y}.{ext}` 散文件目录
    Directory {
        /// 目录根路径
        root: PathBuf,
        /// 优先尝试的扩展名
        preferred_ext: Option<String>,
    },
}

impl TileDataSource {
    /// 打开指定路径的瓦片数据源（自动识别目录或 MBTiles）。
    pub fn open(path: &Path, format_hint: Option<&str>) -> Result<Self, AppError> {
        if !path.exists() {
            return Err(AppError::new(
                ErrorCode::NotFound,
                "数据集文件或目录不存在，无法导出",
            ));
        }
        if path.is_dir() {
            let preferred_ext = format_hint.and_then(|f| match f.to_ascii_lowercase().as_str() {
                "jpg" | "jpeg" => Some("jpg".to_owned()),
                "png" => Some("png".to_owned()),
                "webp" => Some("webp".to_owned()),
                _ => None,
            });
            Ok(Self::Directory {
                root: path.to_path_buf(),
                preferred_ext,
            })
        } else {
            let reader =
                open_mbtiles_reader(path, MbtilesMode::ReadOnly).map_err(AppError::from)?;
            Ok(Self::Mbtiles(reader))
        }
    }

    /// 返回数据集中实际包含瓦片的缩放级别（升序）。
    pub fn zooms(&self) -> Result<Vec<u8>, AppError> {
        match self {
            Self::Mbtiles(r) => r.zooms().map_err(AppError::from),
            Self::Directory { root, .. } => {
                let mut set = BTreeSet::new();
                if let Ok(entries) = std::fs::read_dir(root) {
                    for ent in entries.flatten() {
                        if !ent.path().is_dir() {
                            continue;
                        }
                        if let Some(name) = ent.file_name().to_str()
                            && let Ok(z) = name.parse::<u8>()
                            && z <= 22
                            && dir_has_any_tile(&ent.path())
                        {
                            set.insert(z);
                        }
                    }
                }
                Ok(set.into_iter().collect())
            }
        }
    }

    /// 返回某级别实际存在瓦片的 XYZ 行列外包框 `(x0, y0, x1, y1)`。
    pub fn tile_bbox(&self, z: u8) -> Result<Option<(u32, u32, u32, u32)>, AppError> {
        match self {
            Self::Mbtiles(r) => r.tile_bbox(z).map_err(AppError::from),
            Self::Directory { root, .. } => {
                let z_dir = root.join(z.to_string());
                if !z_dir.is_dir() {
                    return Ok(None);
                }
                let mut bbox: Option<(u32, u32, u32, u32)> = None;
                let entries = std::fs::read_dir(&z_dir).map_err(|e| {
                    AppError::new(ErrorCode::Io, "读取瓦片级别目录失败").with_detail(e.to_string())
                })?;
                for x_ent in entries.flatten() {
                    let x_path = x_ent.path();
                    if !x_path.is_dir() {
                        continue;
                    }
                    let Some(x) = x_ent
                        .file_name()
                        .to_str()
                        .and_then(|s| s.parse::<u32>().ok())
                    else {
                        continue;
                    };
                    let Ok(y_entries) = std::fs::read_dir(&x_path) else {
                        continue;
                    };
                    for y_ent in y_entries.flatten() {
                        let yp = y_ent.path();
                        if !is_tile_ext(yp.extension().and_then(|e| e.to_str())) {
                            continue;
                        }
                        let Some(y) = yp
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .and_then(|s| s.parse::<u32>().ok())
                        else {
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
        }
    }

    /// 读取单张瓦片字节。
    pub fn get_tile(&self, z: u8, x: u32, y: u32) -> Result<Option<Bytes>, AppError> {
        match self {
            Self::Mbtiles(r) => r.get(z, x, y).map_err(AppError::from),
            Self::Directory {
                root,
                preferred_ext,
            } => read_dir_tile_bytes(root, preferred_ext.as_deref(), z, x, y),
        }
    }

    /// 读取某一行 `y` 在 `x0..=x1` 范围内的所有瓦片 `(x, bytes)`。
    pub fn read_row(&self, z: u8, y: u32, x0: u32, x1: u32) -> Result<Vec<(u32, Bytes)>, AppError> {
        match self {
            Self::Mbtiles(r) => {
                let rows = r.rows(z, y, y).map_err(AppError::from)?;
                Ok(rows
                    .into_iter()
                    .filter(|(_, x, _)| *x >= x0 && *x <= x1)
                    .map(|(_, x, data)| (x, data))
                    .collect())
            }
            Self::Directory {
                root,
                preferred_ext,
            } => {
                let mut out = Vec::new();
                for x in x0..=x1 {
                    if let Some(bytes) =
                        read_dir_tile_bytes(root, preferred_ext.as_deref(), z, x, y)?
                    {
                        out.push((x, bytes));
                    }
                }
                Ok(out)
            }
        }
    }

    /// 尝试读取数据集中内嵌的下载区域多边形（MBTiles `smk:area`）。
    #[must_use]
    pub fn embedded_area(&self) -> Option<AreaSpec> {
        match self {
            Self::Mbtiles(r) => {
                let meta = r.metadata().ok()?;
                let raw = meta.get("smk:area")?;
                serde_json::from_str::<AreaSpec>(raw).ok()
            }
            Self::Directory { .. } => None,
        }
    }
}

fn is_tile_ext(ext: Option<&str>) -> bool {
    matches!(
        ext.map(str::to_ascii_lowercase).as_deref(),
        Some("png" | "jpg" | "jpeg" | "webp")
    )
}

fn dir_has_any_tile(z_dir: &Path) -> bool {
    let Ok(x_entries) = std::fs::read_dir(z_dir) else {
        return false;
    };
    for x_ent in x_entries.flatten() {
        let xp = x_ent.path();
        if !xp.is_dir() {
            continue;
        }
        if let Ok(y_entries) = std::fs::read_dir(&xp) {
            for y_ent in y_entries.flatten() {
                if is_tile_ext(y_ent.path().extension().and_then(|e| e.to_str())) {
                    return true;
                }
            }
        }
    }
    false
}

fn read_dir_tile_bytes(
    root: &Path,
    preferred_ext: Option<&str>,
    z: u8,
    x: u32,
    y: u32,
) -> Result<Option<Bytes>, AppError> {
    let base = root.join(z.to_string()).join(x.to_string());
    if !base.is_dir() {
        return Ok(None);
    }
    let mut candidates: [&str; 4] = ["jpg", "png", "webp", "jpeg"];
    if let Some(pref) = preferred_ext
        && let Some(pos) = candidates.iter().position(|&c| c == pref)
    {
        candidates.swap(0, pos);
    }
    for ext in candidates {
        let file = base.join(format!("{y}.{ext}"));
        if file.is_file() {
            let data = std::fs::read(&file).map_err(|e| {
                AppError::new(ErrorCode::Io, "读取瓦片文件失败").with_detail(e.to_string())
            })?;
            return Ok(Some(Bytes::from(data)));
        }
    }
    Ok(None)
}
