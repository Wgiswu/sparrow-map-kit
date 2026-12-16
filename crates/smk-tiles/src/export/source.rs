//! 导出用统一离线瓦片数据源（透明兼容 MBTiles 与 ZXY / ZYX / TMS / ArcGIS 散文件目录）。

use crate::tile_layout::{DirTileResolver, TileDirLayout};
use bytes::Bytes;
use smk_core::{AppError, ErrorCode};
use smk_geo::AreaSpec;
use smk_store::{MbtilesMode, MbtilesReader, open_mbtiles_reader};
use std::path::Path;

/// 离线瓦片数据源（单线程顺序或加锁按需读取）。
pub enum TileDataSource {
    /// MBTiles SQLite 文件
    Mbtiles(MbtilesReader),
    /// 散文件瓦片目录（通过统一 `DirTileResolver` 支持多种目录结构）
    Directory(DirTileResolver),
}

impl TileDataSource {
    /// 打开指定路径的瓦片数据源（默认自动识别目录或 MBTiles，目录未指定布局时优先探测 ArcGIS 或默认 ZXY）。
    pub fn open(path: &Path, format_hint: Option<&str>) -> Result<Self, AppError> {
        Self::open_with_layout(path, format_hint, None)
    }

    /// 打开指定路径的瓦片数据源并指定散文件目录结构布局。
    pub fn open_with_layout(
        path: &Path,
        format_hint: Option<&str>,
        layout: Option<TileDirLayout>,
    ) -> Result<Self, AppError> {
        if !path.exists() {
            return Err(AppError::new(
                ErrorCode::NotFound,
                "数据集文件或目录不存在，无法导出",
            ));
        }
        if path.is_dir() {
            Ok(Self::Directory(DirTileResolver::open(
                path,
                format_hint,
                layout,
            )))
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
            Self::Directory(resolver) => resolver.zooms(),
        }
    }

    /// 返回某级别实际存在瓦片的规范 XYZ 行列外包框 `(x0, y0, x1, y1)`。
    pub fn tile_bbox(&self, z: u8) -> Result<Option<(u32, u32, u32, u32)>, AppError> {
        match self {
            Self::Mbtiles(r) => r.tile_bbox(z).map_err(AppError::from),
            Self::Directory(resolver) => resolver.tile_bbox(z),
        }
    }

    /// 按规范 XYZ 坐标读取单张瓦片字节。
    pub fn get_tile(&self, z: u8, x: u32, y: u32) -> Result<Option<Bytes>, AppError> {
        match self {
            Self::Mbtiles(r) => r.get(z, x, y).map_err(AppError::from),
            Self::Directory(resolver) => resolver.read_tile(z, x, y),
        }
    }

    /// 读取规范 XYZ 某一行 `y` 在 `x0..=x1` 范围内的所有瓦片 `(x, bytes)`。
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
            Self::Directory(resolver) => {
                let mut out = Vec::new();
                for x in x0..=x1 {
                    if let Some(bytes) = resolver.read_tile(z, x, y)? {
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
            Self::Directory(_) => None,
        }
    }
}
