//! 数据集元数据记录与查询管理。

use crate::tile_layout::TileDirLayout;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use smk_core::{AppError, DatasetId, Datum, ErrorCode};
use smk_store::Catalog;
use std::path::{Path, PathBuf};
use std::str::FromStr;

/// 数据集类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum DatasetKind {
    /// 瓦片数据集（MBTiles / 散文件目录）
    Tiles,
    /// Cesium 3D 地形数据集（Quantized-Mesh 1.0 `.terrain` + `layer.json`）
    Terrain,
    /// 气象格点数据集（Zarr）
    Grid,
}

impl DatasetKind {
    /// 数据库存储字符串。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tiles => "tiles",
            Self::Terrain => "terrain",
            Self::Grid => "grid",
        }
    }
}

impl FromStr for DatasetKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "tiles" => Ok(Self::Tiles),
            "terrain" => Ok(Self::Terrain),
            "grid" => Ok(Self::Grid),
            other => Err(format!("未知数据集类型: {other}")),
        }
    }
}

/// 暴露给前端与 CLI 的数据集描述。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct DatasetInfo {
    /// 数据集 ID
    pub id: DatasetId,
    /// 类别
    pub kind: DatasetKind,
    /// 显示标题
    pub title: String,
    /// 磁盘路径
    pub path: String,
    /// 磁盘文件或目录当前是否存在
    #[serde(default = "default_exists")]
    pub exists: bool,
    /// 占用空间（字节）
    pub bytes: u64,
    /// 最小级别
    pub min_zoom: Option<u8>,
    /// 最大级别
    pub max_zoom: Option<u8>,
    /// WGS84 外包框 `[w, s, e, n]`
    pub bounds: Option<[f64; 4]>,
    /// 图像格式（`png` | `jpeg` | `webp` | `mixed`）
    pub format: Option<String>,
    /// 来源图源 ID
    pub source_id: Option<String>,
    /// 大地基准
    pub datum: Option<Datum>,
    /// 散文件瓦片目录结构（`None` 视为标准 `Zxy`；MBTiles / 地形集为 `None`）
    #[serde(default)]
    pub tile_layout: Option<TileDirLayout>,
    /// 版权声明
    pub attribution: Option<String>,
    /// 创建时间（Unix ms）
    pub created_at: i64,
}

const fn default_exists() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DatasetMetaBlob {
    bytes: u64,
    min_zoom: Option<u8>,
    max_zoom: Option<u8>,
    bounds: Option<[f64; 4]>,
    format: Option<String>,
    source_id: Option<String>,
    datum: Option<Datum>,
    #[serde(default)]
    tile_layout: Option<TileDirLayout>,
    attribution: Option<String>,
}

impl DatasetInfo {
    fn to_meta_json(&self) -> Result<String, AppError> {
        let blob = DatasetMetaBlob {
            bytes: self.bytes,
            min_zoom: self.min_zoom,
            max_zoom: self.max_zoom,
            bounds: self.bounds,
            format: self.format.clone(),
            source_id: self.source_id.clone(),
            datum: self.datum,
            tile_layout: self.tile_layout,
            attribution: self.attribution.clone(),
        };
        serde_json::to_string(&blob).map_err(AppError::internal)
    }

    fn from_row(
        id: String,
        kind_str: &str,
        title: String,
        path: String,
        meta_json: &str,
        created_at: i64,
    ) -> Self {
        let kind = DatasetKind::from_str(kind_str).unwrap_or(DatasetKind::Tiles);
        let blob: DatasetMetaBlob = serde_json::from_str(meta_json).unwrap_or(DatasetMetaBlob {
            bytes: 0,
            min_zoom: None,
            max_zoom: None,
            bounds: None,
            format: None,
            source_id: None,
            datum: None,
            tile_layout: None,
            attribution: None,
        });
        let exists = Path::new(&path).exists();
        let file_bytes = std::fs::metadata(&path).map_or(blob.bytes, |m| m.len());
        Self {
            id,
            kind,
            title,
            path,
            exists,
            bytes: file_bytes.max(blob.bytes),
            min_zoom: blob.min_zoom,
            max_zoom: blob.max_zoom,
            bounds: blob.bounds,
            format: blob.format,
            source_id: blob.source_id,
            datum: blob.datum,
            tile_layout: blob.tile_layout,
            attribution: blob.attribution,
            created_at,
        }
    }
}

/// 在 Catalog 中登记新数据集。
pub async fn insert_dataset(catalog: &Catalog, info: &DatasetInfo) -> Result<(), AppError> {
    let meta_json = info.to_meta_json()?;
    let info = info.clone();
    catalog
        .write(move |tx| {
            tx.execute(
                "INSERT OR REPLACE INTO datasets(id, kind, title, path, meta_json, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    info.id,
                    info.kind.as_str(),
                    info.title,
                    info.path,
                    meta_json,
                    info.created_at
                ],
            )?;
            Ok(())
        })
        .await
        .map_err(AppError::from)
}

/// 更新数据集元数据。
pub async fn update_dataset(catalog: &Catalog, info: &DatasetInfo) -> Result<(), AppError> {
    insert_dataset(catalog, info).await
}

/// 列出数据集（按创建时间倒序）。
pub async fn list_datasets(
    catalog: &Catalog,
    kind: Option<DatasetKind>,
) -> Result<Vec<DatasetInfo>, AppError> {
    catalog
        .read(move |conn| {
            let mut out = Vec::new();
            if let Some(k) = kind {
                let mut stmt = conn.prepare(
                    "SELECT id, kind, title, path, meta_json, created_at FROM datasets WHERE kind=?1 ORDER BY created_at DESC",
                )?;
                let rows = stmt.query_map(params![k.as_str()], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, i64>(5)?,
                    ))
                })?;
                for item in rows {
                    let (id, k_s, title, path, meta, ts) = item?;
                    out.push(DatasetInfo::from_row(id, &k_s, title, path, &meta, ts));
                }
            } else {
                let mut stmt = conn.prepare(
                    "SELECT id, kind, title, path, meta_json, created_at FROM datasets ORDER BY created_at DESC",
                )?;
                let rows = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, i64>(5)?,
                    ))
                })?;
                for item in rows {
                    let (id, k_s, title, path, meta, ts) = item?;
                    out.push(DatasetInfo::from_row(id, &k_s, title, path, &meta, ts));
                }
            }
            Ok(out)
        })
        .await
        .map_err(AppError::from)
}

/// 查询单个数据集详情。
pub async fn get_dataset(catalog: &Catalog, id: &str) -> Result<DatasetInfo, AppError> {
    let did = id.to_owned();
    let row = catalog
        .read(move |conn| {
            conn.query_row(
                "SELECT id, kind, title, path, meta_json, created_at FROM datasets WHERE id=?1",
                params![did],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, i64>(5)?,
                    ))
                },
            )
            .optional()
            .map_err(smk_store::StoreError::from)
        })
        .await
        .map_err(AppError::from)?;

    let Some((id, kind_s, title, path, meta, ts)) = row else {
        return Err(AppError::new(ErrorCode::NotFound, "数据集不存在"));
    };
    Ok(DatasetInfo::from_row(id, &kind_s, title, path, &meta, ts))
}

/// 删除数据集记录；`delete_files = true` 时在无其它数据集共享同一路径的前提下同步删除磁盘文件/目录。
pub async fn delete_dataset_with_options(
    catalog: &Catalog,
    id: &str,
    delete_files: bool,
) -> Result<(), AppError> {
    let did = id.to_owned();
    let path_str: Option<String> = catalog
        .write(move |tx| {
            let p: Option<String> = tx
                .query_row("SELECT path FROM datasets WHERE id=?1", params![did], |r| {
                    r.get(0)
                })
                .optional()?;
            let Some(p) = p else {
                return Err(smk_store::StoreError::App(AppError::new(
                    ErrorCode::NotFound,
                    "数据集不存在",
                )));
            };
            tx.execute("DELETE FROM datasets WHERE id=?1", params![did])?;
            tx.execute(
                "UPDATE tasks SET dataset_id=NULL WHERE dataset_id=?1",
                params![did],
            )?;
            if !delete_files {
                return Ok(None);
            }
            let still_referenced: i64 = tx.query_row(
                "SELECT COUNT(*) FROM datasets WHERE path=?1",
                params![p],
                |r| r.get(0),
            )?;
            if still_referenced > 0 {
                Ok(None)
            } else {
                Ok(Some(p))
            }
        })
        .await
        .map_err(AppError::from)?;

    if let Some(p) = path_str {
        let pb = PathBuf::from(&p);
        if pb.is_dir() {
            let _ = std::fs::remove_dir_all(&pb);
        } else {
            let _ = std::fs::remove_file(&pb);
            let _ = std::fs::remove_file(format!("{p}-wal"));
            let _ = std::fs::remove_file(format!("{p}-shm"));
        }
    }
    Ok(())
}

/// 删除数据集记录及其磁盘文件（孤立任务保留 `dataset_id = NULL`）。
pub async fn delete_dataset(catalog: &Catalog, id: &str) -> Result<(), AppError> {
    delete_dataset_with_options(catalog, id, true).await
}
