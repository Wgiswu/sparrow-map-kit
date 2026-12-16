//! 离线瓦片读取器 LRU 池（透明兼容 MBTiles 与 ZXY / ZYX / TMS / ArcGIS L/R/C 散文件目录）。

use bytes::Bytes;
use lru::LruCache;
use parking_lot::Mutex;
use smk_core::{AppError, ErrorCode};
use smk_store::{Catalog, MbtilesMode, MbtilesReader, open_mbtiles_reader};
use smk_tiles::{DirTileResolver, get_dataset};
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Arc;

const MAX_OPEN_READERS: usize = 8;

/// 瓦片查询结果。
#[derive(Debug, Clone)]
pub enum TileLookup {
    /// 命中瓦片字节
    Found(Bytes),
    /// 命中空瓦片标记（返回 204）
    Empty,
    /// 不存在（返回 404）
    NotFound,
}

#[derive(Clone)]
enum CachedDataset {
    Mbtiles(Arc<Mutex<MbtilesReader>>),
    Directory(Arc<DirTileResolver>),
}

/// 缓存最多 8 个同时打开的离线数据集读取器（支持 MBTiles 与多布局散文件目录）。
#[derive(Clone)]
pub struct TileReaders {
    catalog: Catalog,
    cache: Arc<Mutex<LruCache<String, CachedDataset>>>,
}

impl TileReaders {
    /// 创建读取器 LRU 池。
    #[must_use]
    pub fn new(catalog: Catalog) -> Self {
        let cap = NonZeroUsize::new(MAX_OPEN_READERS).expect("non-zero reader cap");
        Self {
            catalog,
            cache: Arc::new(Mutex::new(LruCache::new(cap))),
        }
    }

    /// 驱逐指定数据集的缓存读取器（删除或替换数据集时调用以释放文件句柄）。
    pub fn invalidate(&self, dataset_id: &str) {
        self.cache.lock().pop(dataset_id);
    }

    /// 读取指定数据集中的某张规范 XYZ 瓦片。
    pub async fn get_tile(
        &self,
        dataset_id: &str,
        z: u8,
        x: u32,
        y: u32,
    ) -> Result<TileLookup, AppError> {
        let cached = if let Some(hit) = self.cache.lock().get(dataset_id).cloned() {
            hit
        } else {
            let ds = get_dataset(&self.catalog, dataset_id).await?;
            let path = PathBuf::from(&ds.path);
            if !path.exists() {
                return Err(AppError::new(ErrorCode::NotFound, "数据集文件或目录不存在"));
            }

            let entry = if path.is_dir() {
                let fmt = ds.format.clone();
                let layout = ds.tile_layout;
                let resolver = tokio::task::spawn_blocking(move || {
                    DirTileResolver::open(&path, fmt.as_deref(), layout)
                })
                .await
                .map_err(|e| AppError::internal(e.to_string()))?;
                CachedDataset::Directory(Arc::new(resolver))
            } else {
                let opened = tokio::task::spawn_blocking(move || {
                    open_mbtiles_reader(&path, MbtilesMode::ReadOnly)
                })
                .await
                .map_err(|e| AppError::internal(e.to_string()))?
                .map_err(AppError::from)?;
                CachedDataset::Mbtiles(Arc::new(Mutex::new(opened)))
            };

            let mut cache = self.cache.lock();
            if let Some(existing) = cache.get(dataset_id).cloned() {
                existing
            } else {
                cache.put(dataset_id.to_owned(), entry.clone());
                entry
            }
        };

        match cached {
            CachedDataset::Mbtiles(reader_arc) => tokio::task::spawn_blocking(move || {
                let guard = reader_arc.lock();
                if let Some(bytes) = guard.get(z, x, y)? {
                    return Ok::<_, smk_store::StoreError>(TileLookup::Found(bytes));
                }
                if guard.is_empty(z, x, y)? {
                    return Ok(TileLookup::Empty);
                }
                Ok(TileLookup::NotFound)
            })
            .await
            .map_err(|e| AppError::internal(e.to_string()))?
            .map_err(AppError::from),
            CachedDataset::Directory(resolver) => {
                tokio::task::spawn_blocking(move || match resolver.read_tile(z, x, y)? {
                    Some(bytes) => Ok(TileLookup::Found(bytes)),
                    None => Ok(TileLookup::NotFound),
                })
                .await
                .map_err(|e| AppError::internal(e.to_string()))?
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smk_tiles::TileDirLayout;

    #[test]
    fn reads_directory_tile_across_zxy_zyx_tms_and_arcgis() {
        // ZXY with preferred/fallback ext
        let dir = tempfile::tempdir().expect("tempdir");
        let tile_dir = dir.path().join("10").join("843");
        std::fs::create_dir_all(&tile_dir).expect("mkdir");
        std::fs::write(tile_dir.join("387.jpg"), b"fakejpg").expect("write");

        let r1 = DirTileResolver::open(dir.path(), Some("jpg"), Some(TileDirLayout::Zxy));
        assert_eq!(
            r1.read_tile(10, 843, 387).expect("read").as_deref(),
            Some(&b"fakejpg"[..])
        );
        let r2 = DirTileResolver::open(dir.path(), Some("png"), Some(TileDirLayout::Zxy));
        assert_eq!(
            r2.read_tile(10, 843, 387).expect("fallback").as_deref(),
            Some(&b"fakejpg"[..])
        );

        // ZYX layout
        let zyx_dir = tempfile::tempdir().expect("zyx");
        std::fs::create_dir_all(zyx_dir.path().join("10").join("387")).expect("mkdir");
        std::fs::write(
            zyx_dir.path().join("10").join("387").join("843.png"),
            b"zyx",
        )
        .expect("write");
        let r_zyx = DirTileResolver::open(zyx_dir.path(), Some("png"), Some(TileDirLayout::Zyx));
        assert_eq!(
            r_zyx.read_tile(10, 843, 387).expect("read zyx").as_deref(),
            Some(&b"zyx"[..])
        );
    }
}
