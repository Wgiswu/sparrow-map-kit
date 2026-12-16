//! 离线瓦片读取器 LRU 池（同时支持 MBTiles 与 `{z}/{x}/{y}.{ext}` 散文件目录）。

use bytes::Bytes;
use lru::LruCache;
use parking_lot::Mutex;
use smk_core::{AppError, ErrorCode};
use smk_store::{Catalog, MbtilesMode, MbtilesReader, open_mbtiles_reader};
use smk_tiles::get_dataset;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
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
    Directory {
        root: PathBuf,
        preferred_ext: Option<String>,
    },
}

/// 缓存最多 8 个同时打开的离线数据集读取器（支持 MBTiles 与目录存储）。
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

    /// 读取指定数据集中的某张瓦片。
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
                CachedDataset::Directory {
                    root: path,
                    preferred_ext: normalize_ext(ds.format.as_deref()),
                }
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
            CachedDataset::Directory {
                root,
                preferred_ext,
            } => tokio::task::spawn_blocking(move || {
                read_dir_tile(&root, preferred_ext.as_deref(), z, x, y)
            })
            .await
            .map_err(|e| AppError::internal(e.to_string()))?,
        }
    }
}

fn normalize_ext(fmt: Option<&str>) -> Option<String> {
    match fmt?.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => Some("jpg".to_owned()),
        "png" => Some("png".to_owned()),
        "webp" => Some("webp".to_owned()),
        _ => None,
    }
}

fn read_dir_tile(
    root: &Path,
    preferred_ext: Option<&str>,
    z: u8,
    x: u32,
    y: u32,
) -> Result<TileLookup, AppError> {
    let base = root.join(z.to_string()).join(x.to_string());
    if !base.is_dir() {
        return Ok(TileLookup::NotFound);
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
            let bytes = std::fs::read(&file).map_err(|e| {
                AppError::new(ErrorCode::Io, "读取离线瓦片文件失败").with_detail(e.to_string())
            })?;
            return Ok(TileLookup::Found(Bytes::from(bytes)));
        }
    }
    Ok(TileLookup::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_directory_tile_by_preferred_or_fallback_ext() {
        let dir = tempfile::tempdir().expect("tempdir");
        let tile_dir = dir.path().join("10").join("843");
        std::fs::create_dir_all(&tile_dir).expect("mkdir");
        std::fs::write(tile_dir.join("387.jpg"), b"fakejpg").expect("write");

        let hit = read_dir_tile(dir.path(), Some("jpg"), 10, 843, 387).expect("read");
        assert!(matches!(hit, TileLookup::Found(b) if b.as_ref() == b"fakejpg"));

        let fallback = read_dir_tile(dir.path(), Some("png"), 10, 843, 387).expect("fallback");
        assert!(matches!(fallback, TileLookup::Found(b) if b.as_ref() == b"fakejpg"));

        let miss = read_dir_tile(dir.path(), Some("jpg"), 10, 843, 999).expect("miss");
        assert!(matches!(miss, TileLookup::NotFound));
    }
}
