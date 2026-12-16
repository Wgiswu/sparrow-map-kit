//! GeoJSON 区域导入。

use crate::error::GeoError;
use crate::types::{AreaSpec, MultiPolygonDto};
use geojson::{Feature, GeoJson, Geometry, Value};
use smk_core::Datum;
use std::fs;
use std::path::Path;

pub fn import_geojson(path: &Path) -> Result<Vec<AreaSpec>, GeoError> {
    let text = fs::read_to_string(path)?;
    let gj: GeoJson = text
        .parse()
        .map_err(|e: geojson::Error| GeoError::GeometryInvalid(format!("GeoJSON 解析失败: {e}")))?;

    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("区域");

    let mut out = Vec::new();
    match gj {
        GeoJson::Geometry(geom) => {
            if let Some(mp) = geometry_to_multipolygon(&geom) {
                out.push(AreaSpec {
                    geometry: mp,
                    datum: Datum::Wgs84,
                    buffer_tiles: 0,
                    label: Some(format!("{stem}#1")),
                });
            }
        }
        GeoJson::Feature(feat) => {
            if let Some(area) = feature_to_area(&feat, stem, 1) {
                out.push(area);
            }
        }
        GeoJson::FeatureCollection(fc) => {
            for (idx, feat) in fc.features.iter().enumerate() {
                if let Some(area) = feature_to_area(feat, stem, idx + 1) {
                    out.push(area);
                }
            }
        }
    }

    if out.is_empty() {
        return Err(GeoError::GeometryInvalid(
            "GeoJSON 中未包含有效的 Polygon 或 MultiPolygon 要素".to_owned(),
        ));
    }
    Ok(out)
}

fn feature_to_area(feat: &Feature, stem: &str, seq: usize) -> Option<AreaSpec> {
    let geom = feat.geometry.as_ref()?;
    let mp = geometry_to_multipolygon(geom)?;
    let label = extract_label(feat).unwrap_or_else(|| format!("{stem}#{seq}"));
    Some(AreaSpec {
        geometry: mp,
        datum: Datum::Wgs84,
        buffer_tiles: 0,
        label: Some(label),
    })
}

fn extract_label(feat: &Feature) -> Option<String> {
    let props = feat.properties.as_ref()?;
    for key in ["name", "NAME", "名称", "Name"] {
        if let Some(val) = props.get(key)
            && let Some(s) = val.as_str()
        {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

fn geometry_to_multipolygon(geom: &Geometry) -> Option<MultiPolygonDto> {
    match &geom.value {
        Value::Polygon(rings) => Some(MultiPolygonDto {
            polygons: vec![convert_rings(rings)],
        }),
        Value::MultiPolygon(polys) => Some(MultiPolygonDto {
            polygons: polys.iter().map(|r| convert_rings(r)).collect(),
        }),
        Value::GeometryCollection(geoms) => {
            let mut polygons = Vec::new();
            for g in geoms {
                if let Some(sub) = geometry_to_multipolygon(g) {
                    polygons.extend(sub.polygons);
                }
            }
            if polygons.is_empty() {
                None
            } else {
                Some(MultiPolygonDto { polygons })
            }
        }
        _ => None,
    }
}

fn convert_rings(rings: &[Vec<Vec<f64>>]) -> Vec<Vec<[f64; 2]>> {
    rings
        .iter()
        .map(|ring| {
            ring.iter()
                .filter_map(|pt| {
                    if pt.len() >= 2 {
                        Some([pt[0], pt[1]])
                    } else {
                        None
                    }
                })
                .collect()
        })
        .collect()
}
