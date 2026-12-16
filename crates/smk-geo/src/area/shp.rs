//! Shapefile（`.shp` 与 `.zip`）区域导入。

use crate::error::GeoError;
use crate::types::{AreaSpec, MultiPolygonDto};
use shapefile::dbase::{FieldValue, Record};
use shapefile::{PolygonRing, Shape};
use smk_core::Datum;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use zip::ZipArchive;

pub fn import_zip(path: &Path) -> Result<Vec<AreaSpec>, GeoError> {
    let file = File::open(path)?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| GeoError::GeometryInvalid(format!("无法打开 ZIP 压缩包: {e}")))?;

    let temp_dir = tempfile::tempdir()?;
    let mut first_shp: Option<PathBuf> = None;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| GeoError::GeometryInvalid(format!("读取 ZIP 条目失败: {e}")))?;
        let Some(rel_path) = entry.enclosed_name() else {
            continue;
        };
        let out_path = temp_dir.path().join(&rel_path);
        if entry.is_dir() {
            fs::create_dir_all(&out_path)?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out_file = File::create(&out_path)?;
            io::copy(&mut entry, &mut out_file)?;
            if first_shp.is_none()
                && out_path
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("shp"))
            {
                first_shp = Some(out_path);
            }
        }
    }

    let shp_path = first_shp
        .ok_or_else(|| GeoError::GeometryInvalid("ZIP 压缩包中未找到 .shp 文件".to_owned()))?;
    import_shp(&shp_path)
}

pub fn import_shp(path: &Path) -> Result<Vec<AreaSpec>, GeoError> {
    let prj_path = path.with_extension("prj");
    if prj_path.exists() {
        let prj = fs::read_to_string(&prj_path)?;
        let upper = prj.to_ascii_uppercase();
        if !upper.contains("GEOGCS") || upper.contains("PROJCS") {
            return Err(GeoError::Unsupported(
                "暂不支持投影坐标系的 Shapefile，请先转换为 WGS84".to_owned(),
            ));
        }
    }

    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Shapefile");

    let mut reader = shapefile::Reader::from_path(path)
        .map_err(|e| GeoError::GeometryInvalid(format!("无法读取 Shapefile: {e}")))?;

    let mut out = Vec::new();
    for (idx, item) in reader.iter_shapes_and_records().enumerate() {
        let (shape, record) =
            item.map_err(|e| GeoError::GeometryInvalid(format!("读取 Shapefile 要素失败: {e}")))?;
        if let Some(mp) = shape_to_multipolygon(shape) {
            let label =
                extract_record_label(&record).unwrap_or_else(|| format!("{stem}#{}", idx + 1));
            out.push(AreaSpec {
                geometry: mp,
                datum: Datum::Wgs84,
                buffer_tiles: 0,
                label: Some(label),
            });
        }
    }

    if out.is_empty() {
        return Err(GeoError::GeometryInvalid(
            "Shapefile 中未包含有效的多边形记录".to_owned(),
        ));
    }
    Ok(out)
}

fn extract_record_label(record: &Record) -> Option<String> {
    for key in ["name", "NAME", "名称", "Name"] {
        if let Some(FieldValue::Character(Some(s))) = record.get(key) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

fn shape_to_multipolygon(shape: Shape) -> Option<MultiPolygonDto> {
    match shape {
        Shape::Polygon(poly) => Some(rings_from_shp(poly.into_inner(), |p| [p.x, p.y])),
        Shape::PolygonZ(poly) => Some(rings_from_shp(poly.into_inner(), |p| [p.x, p.y])),
        Shape::PolygonM(poly) => Some(rings_from_shp(poly.into_inner(), |p| [p.x, p.y])),
        _ => None,
    }
}

fn rings_from_shp<P>(rings: Vec<PolygonRing<P>>, to_xy: impl Fn(P) -> [f64; 2]) -> MultiPolygonDto {
    let mut polygons: Vec<Vec<Vec<[f64; 2]>>> = Vec::new();
    let mut current: Option<Vec<Vec<[f64; 2]>>> = None;

    for ring in rings {
        match ring {
            PolygonRing::Outer(pts) => {
                if let Some(prev) = current.take() {
                    polygons.push(prev);
                }
                let coords: Vec<[f64; 2]> = pts.into_iter().map(&to_xy).collect();
                current = Some(vec![coords]);
            }
            PolygonRing::Inner(pts) => {
                let coords: Vec<[f64; 2]> = pts.into_iter().map(&to_xy).collect();
                if let Some(cur) = current.as_mut() {
                    cur.push(coords);
                } else {
                    current = Some(vec![coords]);
                }
            }
        }
    }
    if let Some(last) = current {
        polygons.push(last);
    }

    MultiPolygonDto { polygons }
}
