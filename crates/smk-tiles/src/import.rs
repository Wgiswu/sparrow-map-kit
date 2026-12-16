//! 零拷贝纳管导入已有的本地 MBTiles 文件或 `{z}/{x}/{y}.{ext}` 散文件目录。

use crate::datasets::{DatasetInfo, DatasetKind, insert_dataset};
use crate::dir_store::DirectoryMetadata;
use smk_core::{AppError, Datum, ErrorCode, new_id, now_ms};
use smk_geo::{TileCoord, tile_bounds_lnglat};
use smk_net::sniff;
use smk_store::{Catalog, MbtilesMode, open_mbtiles_reader};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn parse_datum_str(s: &str) -> Option<Datum> {
    match s.trim().to_ascii_uppercase().as_str() {
        "WGS84" => Some(Datum::Wgs84),
        "GCJ02" | "GCJ-02" => Some(Datum::Gcj02),
        "BD09" | "BD-09" => Some(Datum::Bd09),
        "CGCS2000" => Some(Datum::Cgcs2000),
        _ => None,
    }
}

fn parse_bounds_csv(raw: &str) -> Option<[f64; 4]> {
    let parts: Vec<f64> = raw
        .split(',')
        .filter_map(|p| p.trim().parse::<f64>().ok())
        .collect();
    if parts.len() == 4 && parts.iter().all(|v| v.is_finite()) {
        Some([parts[0], parts[1], parts[2], parts[3]])
    } else {
        None
    }
}

fn bbox_from_tile_range(z: u8, x0: u32, y0: u32, x1: u32, y1: u32) -> [f64; 4] {
    let nw = tile_bounds_lnglat(TileCoord { z, x: x0, y: y0 });
    let se = tile_bounds_lnglat(TileCoord { z, x: x1, y: y1 });
    [nw[0], se[1], se[2], nw[3]]
}

fn normalize_ext_label(ext: &str) -> Option<&'static str> {
    match ext.to_ascii_lowercase().as_str() {
        "png" => Some("png"),
        "jpg" | "jpeg" => Some("jpg"),
        "webp" => Some("webp"),
        _ => None,
    }
}

/// 零拷贝登记外部 `.mbtiles` 文件为离线数据集。
pub async fn import_mbtiles_dataset(
    catalog: &Catalog,
    path: PathBuf,
    title: Option<String>,
    datum: Option<Datum>,
) -> Result<DatasetInfo, AppError> {
    if !path.is_file() {
        return Err(AppError::new(
            ErrorCode::NotFound,
            "指定的 MBTiles 文件不存在",
        ));
    }

    let path_clone = path.clone();
    let inspected = tokio::task::spawn_blocking(move || inspect_mbtiles_sync(&path_clone))
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;

    let default_title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("导入 MBTiles")
        .to_owned();
    let final_title = title
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
        .or(inspected.meta_name)
        .unwrap_or(default_title);

    let info = DatasetInfo {
        id: new_id(),
        kind: DatasetKind::Tiles,
        title: final_title,
        path: path.to_string_lossy().into_owned(),
        exists: true,
        bytes: inspected.bytes,
        min_zoom: inspected.min_zoom,
        max_zoom: inspected.max_zoom,
        bounds: inspected.bounds,
        format: inspected.format,
        source_id: inspected.source_id,
        datum: datum.or(inspected.datum).or(Some(Datum::Wgs84)),
        attribution: inspected.attribution,
        created_at: now_ms(),
    };

    insert_dataset(catalog, &info).await?;
    Ok(info)
}

struct MbtilesInspection {
    bytes: u64,
    meta_name: Option<String>,
    min_zoom: Option<u8>,
    max_zoom: Option<u8>,
    bounds: Option<[f64; 4]>,
    format: Option<String>,
    source_id: Option<String>,
    datum: Option<Datum>,
    attribution: Option<String>,
}

fn inspect_mbtiles_sync(path: &Path) -> Result<MbtilesInspection, AppError> {
    let reader = open_mbtiles_reader(path, MbtilesMode::ReadOnly).map_err(AppError::from)?;
    let meta = reader.metadata().map_err(AppError::from)?;
    let zooms = reader.zooms().map_err(AppError::from)?;

    let min_zoom = zooms
        .first()
        .copied()
        .or_else(|| meta.get("minzoom").and_then(|s| s.parse::<u8>().ok()));
    let max_zoom = zooms
        .last()
        .copied()
        .or_else(|| meta.get("maxzoom").and_then(|s| s.parse::<u8>().ok()));

    let mut bounds = meta.get("bounds").and_then(|s| parse_bounds_csv(s));
    if bounds.is_none()
        && let Some(ref_z) = zooms.last().copied()
        && let Some((x0, y0, x1, y1)) = reader.tile_bbox(ref_z).map_err(AppError::from)?
    {
        bounds = Some(bbox_from_tile_range(ref_z, x0, y0, x1, y1));
    }

    let mut format = meta
        .get("format")
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    if format.is_none()
        && let Some(sample) = reader.sample_tile().map_err(AppError::from)?
        && let Some(fmt) = sniff(&sample)
    {
        format = Some(fmt.ext().to_owned());
    }

    let bytes = std::fs::metadata(path).map_or(0, |m| m.len());
    let meta_name = meta
        .get("name")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let source_id = meta
        .get("smk:source")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let datum = meta.get("smk:datum").and_then(|s| parse_datum_str(s));
    let attribution = meta
        .get("attribution")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    Ok(MbtilesInspection {
        bytes,
        meta_name,
        min_zoom,
        max_zoom,
        bounds,
        format,
        source_id,
        datum,
        attribution,
    })
}

/// 零拷贝扫描并登记已有的 `{z}/{x}/{y}.{ext}` 散文件瓦片目录为离线数据集。
pub async fn import_directory_dataset(
    catalog: &Catalog,
    dir: PathBuf,
    title: Option<String>,
    datum: Option<Datum>,
) -> Result<DatasetInfo, AppError> {
    if !dir.is_dir() {
        return Err(AppError::new(ErrorCode::NotFound, "指定的瓦片目录不存在"));
    }

    let dir_clone = dir.clone();
    let inspected = tokio::task::spawn_blocking(move || inspect_directory_sync(&dir_clone))
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;

    let default_title = dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("导入瓦片目录")
        .to_owned();
    let final_title = title
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
        .or(inspected.meta_name)
        .unwrap_or(default_title);

    let info = DatasetInfo {
        id: new_id(),
        kind: DatasetKind::Tiles,
        title: final_title,
        path: dir.to_string_lossy().into_owned(),
        exists: true,
        bytes: inspected.bytes,
        min_zoom: inspected.min_zoom,
        max_zoom: inspected.max_zoom,
        bounds: inspected.bounds,
        format: inspected.format,
        source_id: inspected.source_id,
        datum: datum.or(inspected.datum).or(Some(Datum::Wgs84)),
        attribution: inspected.attribution,
        created_at: now_ms(),
    };

    insert_dataset(catalog, &info).await?;
    Ok(info)
}

struct DirInspection {
    bytes: u64,
    meta_name: Option<String>,
    min_zoom: Option<u8>,
    max_zoom: Option<u8>,
    bounds: Option<[f64; 4]>,
    format: Option<String>,
    source_id: Option<String>,
    datum: Option<Datum>,
    attribution: Option<String>,
}

fn inspect_directory_sync(root: &Path) -> Result<DirInspection, AppError> {
    let sidecar_meta: Option<DirectoryMetadata> =
        std::fs::read_to_string(root.join("metadata.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok());

    let mut zooms = BTreeSet::<u8>::new();
    let mut formats = BTreeSet::<&'static str>::new();
    let mut total_bytes: u64 = 0;
    let mut tile_count: u64 = 0;
    let mut per_zoom_bbox: std::collections::BTreeMap<u8, (u32, u32, u32, u32)> =
        std::collections::BTreeMap::new();

    let entries = std::fs::read_dir(root)
        .map_err(|e| AppError::new(ErrorCode::Io, "读取瓦片目录失败").with_detail(e.to_string()))?;

    for z_ent in entries.flatten() {
        let z_path = z_ent.path();
        if !z_path.is_dir() {
            continue;
        }
        let Some(z_name) = z_ent.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Ok(z) = z_name.parse::<u8>() else {
            continue;
        };
        if z > 22 {
            continue;
        }

        let Ok(x_entries) = std::fs::read_dir(&z_path) else {
            continue;
        };
        for x_ent in x_entries.flatten() {
            let x_path = x_ent.path();
            if !x_path.is_dir() {
                continue;
            }
            let Some(x_name) = x_ent.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let Ok(x) = x_name.parse::<u32>() else {
                continue;
            };

            let Ok(y_entries) = std::fs::read_dir(&x_path) else {
                continue;
            };
            for y_ent in y_entries.flatten() {
                let y_path = y_ent.path();
                let Some(ext) = y_path.extension().and_then(|e| e.to_str()) else {
                    continue;
                };
                let Some(fmt) = normalize_ext_label(ext) else {
                    continue;
                };
                let Some(stem) = y_path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let Ok(y) = stem.parse::<u32>() else {
                    continue;
                };
                if let Ok(md) = y_ent.metadata()
                    && md.is_file()
                {
                    total_bytes = total_bytes.saturating_add(md.len());
                    tile_count = tile_count.saturating_add(1);
                    zooms.insert(z);
                    formats.insert(fmt);
                    per_zoom_bbox
                        .entry(z)
                        .and_modify(|(x0, y0, x1, y1)| {
                            *x0 = (*x0).min(x);
                            *y0 = (*y0).min(y);
                            *x1 = (*x1).max(x);
                            *y1 = (*y1).max(y);
                        })
                        .or_insert((x, y, x, y));
                }
            }
        }
    }

    if tile_count == 0 {
        return Err(AppError::new(
            ErrorCode::InvalidArgument,
            "未在该目录下找到符合 {z}/{x}/{y}.png|jpg|webp 结构的瓦片文件",
        ));
    }

    let min_zoom = zooms.first().copied();
    let max_zoom = zooms.last().copied();
    let scanned_bounds = per_zoom_bbox
        .iter()
        .next_back()
        .map(|(&z, &(x0, y0, x1, y1))| bbox_from_tile_range(z, x0, y0, x1, y1));

    let format = match formats.len() {
        0 => None,
        1 => formats.first().map(|s| (*s).to_owned()),
        _ => Some("mixed".to_owned()),
    };

    Ok(DirInspection {
        bytes: total_bytes,
        meta_name: sidecar_meta
            .as_ref()
            .map(|m| m.name.trim().to_owned())
            .filter(|s| !s.is_empty()),
        min_zoom,
        max_zoom,
        bounds: sidecar_meta
            .as_ref()
            .and_then(|m| m.bounds)
            .or(scanned_bounds),
        format: format.or_else(|| sidecar_meta.as_ref().map(|m| m.format.clone())),
        source_id: sidecar_meta
            .as_ref()
            .map(|m| m.source_id.clone())
            .filter(|s| !s.is_empty()),
        datum: sidecar_meta
            .as_ref()
            .and_then(|m| parse_datum_str(&m.datum)),
        attribution: sidecar_meta
            .as_ref()
            .map(|m| m.attribution.clone())
            .filter(|s| !s.is_empty()),
    })
}

/// 零拷贝纳管已有 Cesium Quantized-Mesh 1.0 地形目录（包含 `layer.json` 与 `{z}/{x}/{y}.terrain`）。
pub async fn import_terrain_dataset(
    catalog: &Catalog,
    dir_path: PathBuf,
    title: Option<String>,
) -> Result<DatasetInfo, AppError> {
    if !dir_path.is_dir() {
        return Err(AppError::new(
            ErrorCode::NotFound,
            format!("Cesium 地形目录不存在：{}", dir_path.display()),
        ));
    }

    let path_str = dir_path.to_string_lossy().into_owned();
    let scan_path = dir_path.clone();
    let inspected = tokio::task::spawn_blocking(move || inspect_terrain_dir_sync(&scan_path))
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;

    let fallback_name = dir_path
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("外部 Cesium 3D 地形")
        .to_owned();
    let final_title = title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or(inspected.name)
        .unwrap_or(fallback_name);

    let info = DatasetInfo {
        id: new_id(),
        kind: DatasetKind::Terrain,
        title: final_title,
        path: path_str,
        exists: true,
        bytes: inspected.bytes,
        min_zoom: inspected.min_zoom,
        max_zoom: inspected.max_zoom,
        bounds: inspected.bounds,
        format: Some(inspected.format),
        source_id: None,
        datum: Some(Datum::Wgs84),
        attribution: inspected.attribution,
        created_at: now_ms(),
    };

    insert_dataset(catalog, &info).await?;
    Ok(info)
}

struct TerrainDirInspection {
    bytes: u64,
    name: Option<String>,
    min_zoom: Option<u8>,
    max_zoom: Option<u8>,
    bounds: Option<[f64; 4]>,
    format: String,
    attribution: Option<String>,
}

fn inspect_terrain_dir_sync(root: &Path) -> Result<TerrainDirInspection, AppError> {
    let layer_path = root.join("layer.json");
    if !layer_path.is_file() {
        return Err(AppError::new(
            ErrorCode::InvalidArgument,
            "所选目录根部缺少 layer.json，不是标准的 Cesium 地形目录",
        ));
    }
    let layer_txt = std::fs::read_to_string(&layer_path).map_err(|e| {
        AppError::new(ErrorCode::Io, "读取 layer.json 失败").with_detail(e.to_string())
    })?;
    let layer: serde_json::Value = serde_json::from_str(&layer_txt).map_err(|e| {
        AppError::new(ErrorCode::Parse, "解析 layer.json 失败").with_detail(e.to_string())
    })?;

    let mut total_bytes = std::fs::metadata(&layer_path).map_or(0, |m| m.len());
    let mut zooms = BTreeSet::<u8>::new();
    let mut terrain_count = 0u64;

    if let Ok(entries) = std::fs::read_dir(root) {
        for z_ent in entries.flatten() {
            let zp = z_ent.path();
            if !zp.is_dir() {
                continue;
            }
            let Some(Ok(z)) = z_ent.file_name().to_str().map(str::parse::<u8>) else {
                continue;
            };
            if let Ok(x_entries) = std::fs::read_dir(&zp) {
                for x_ent in x_entries.flatten() {
                    let xp = x_ent.path();
                    if !xp.is_dir() {
                        continue;
                    }
                    if let Ok(y_entries) = std::fs::read_dir(&xp) {
                        for y_ent in y_entries.flatten() {
                            let yp = y_ent.path();
                            if yp
                                .extension()
                                .and_then(|e| e.to_str())
                                .is_some_and(|e| e.eq_ignore_ascii_case("terrain"))
                                && let Ok(md) = y_ent.metadata()
                                && md.is_file()
                            {
                                total_bytes = total_bytes.saturating_add(md.len());
                                terrain_count += 1;
                                zooms.insert(z);
                            }
                        }
                    }
                }
            }
        }
    }

    if terrain_count == 0 {
        return Err(AppError::new(
            ErrorCode::InvalidArgument,
            "目录中未扫描到任何 {z}/{x}/{y}.terrain 文件",
        ));
    }

    let bounds = layer
        .get("bounds")
        .and_then(|b| b.as_array())
        .filter(|arr| arr.len() == 4)
        .and_then(|arr| {
            Some([
                arr[0].as_f64()?,
                arr[1].as_f64()?,
                arr[2].as_f64()?,
                arr[3].as_f64()?,
            ])
        });
    let min_zoom = layer
        .get("minzoom")
        .and_then(serde_json::Value::as_u64)
        .and_then(|v| u8::try_from(v).ok())
        .or_else(|| zooms.iter().next().copied());
    let max_zoom = layer
        .get("maxzoom")
        .and_then(serde_json::Value::as_u64)
        .and_then(|v| u8::try_from(v).ok())
        .or_else(|| zooms.iter().next_back().copied());
    let name = layer
        .get("name")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let format = layer
        .get("format")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("quantized-mesh-1.0")
        .to_owned();
    let attribution = layer
        .get("attribution")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    Ok(TerrainDirInspection {
        bytes: total_bytes,
        name,
        min_zoom,
        max_zoom,
        bounds,
        format,
        attribution,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datasets::{delete_dataset_with_options, get_dataset};
    use smk_store::{InitMeta, TileWrite, create_mbtiles, open_mbtiles_writer, xxh3_hash128};

    #[tokio::test]
    async fn import_directory_scans_zooms_bounds_and_preserves_files_on_soft_delete() {
        let tmp = tempfile::tempdir().expect("tmp");
        let catalog = Catalog::open(&tmp.path().join("catalog.sqlite")).expect("catalog");
        let root = tmp.path().join("my_xyz_tiles");
        std::fs::create_dir_all(root.join("10").join("843")).expect("mkdir");
        std::fs::create_dir_all(root.join("11").join("1686")).expect("mkdir");
        std::fs::write(root.join("10").join("843").join("387.png"), b"tile-a").expect("w1");
        std::fs::write(root.join("11").join("1686").join("774.png"), b"tile-bb").expect("w2");

        let ds = import_directory_dataset(&catalog, root.clone(), None, Some(Datum::Gcj02))
            .await
            .expect("import dir");
        assert_eq!(ds.title, "my_xyz_tiles");
        assert_eq!(ds.min_zoom, Some(10));
        assert_eq!(ds.max_zoom, Some(11));
        assert_eq!(ds.format.as_deref(), Some("png"));
        assert_eq!(ds.datum, Some(Datum::Gcj02));
        assert!(ds.bounds.is_some());
        assert!(ds.bytes >= 13);

        // 仅移除列表记录时，磁盘原始目录必须完好保留
        delete_dataset_with_options(&catalog, &ds.id, false)
            .await
            .expect("soft delete");
        assert!(get_dataset(&catalog, &ds.id).await.is_err());
        assert!(root.join("10").join("843").join("387.png").is_file());
    }

    #[tokio::test]
    async fn import_mbtiles_reads_metadata_and_bounds() {
        let tmp = tempfile::tempdir().expect("tmp");
        let catalog = Catalog::open(&tmp.path().join("catalog.sqlite")).expect("catalog");
        let mb_path = tmp.path().join("ext.mbtiles");
        create_mbtiles(
            &mb_path,
            &InitMeta {
                name: "外部离线包".to_owned(),
                format: "png".to_owned(),
                attribution: "Ext".to_owned(),
                source_id: "custom".to_owned(),
                datum: "WGS84".to_owned(),
                area_json: "{}".to_owned(),
                spec_json: "{}".to_owned(),
                created_at: now_ms(),
            },
        )
        .expect("create");
        let (writer, _rx) = open_mbtiles_writer(&mb_path).expect("writer");
        let bytes = bytes::Bytes::from_static(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]);
        writer
            .send(smk_store::WriterMsg::Tiles(vec![TileWrite {
                z: 4,
                x: 12,
                y: 6,
                idx: 0,
                hash: xxh3_hash128(&bytes),
                data: bytes,
            }]))
            .expect("send");
        writer.close().await.expect("close");

        let ds = import_mbtiles_dataset(&catalog, mb_path.clone(), None, None)
            .await
            .expect("import mbtiles");
        assert_eq!(ds.title, "外部离线包");
        assert_eq!(ds.min_zoom, Some(4));
        assert_eq!(ds.max_zoom, Some(4));
        assert_eq!(ds.format.as_deref(), Some("png"));
        assert_eq!(ds.datum, Some(Datum::Wgs84));
        assert!(ds.bounds.is_some());
    }
}
