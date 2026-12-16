//! 区域文件导入、几何校验与行政区划快捷选区命令。

use crate::state::AppState;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use smk_core::{AppError, Datum, ErrorCode};
use smk_geo::area::{
    ValidateReport, import as import_area, normalize_area, validate as validate_area,
};
use smk_geo::{AreaSpec, MultiPolygonDto};
use std::path::{Path, PathBuf};
use tauri::State;

const DATAV_BASE_URL: &str = "https://geo.datav.aliyun.com/areas_v3/bound";
const MAX_REGION_JSON_BYTES: usize = 24 * 1024 * 1024;
const GLOBAL_ADCODE: &str = "global";

/// 行政区划级联节点。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RegionItem {
    /// 行政区划代码（如 `100000`、`110000`、`110105`）
    pub adcode: String,
    /// 行政区名称
    pub name: String,
    /// 层级（`country` / `province` / `city` / `district`）
    pub level: String,
    /// 中心点 `[lng, lat]`（GCJ-02，与 DataV GeoAtlas 一致）
    pub center: [f64; 2],
    /// 外包框 `[minLng, minLat, maxLng, maxLat]`（GCJ-02，与 DataV GeoAtlas 一致）
    pub bbox: [f64; 4],
    /// 下级区划数量
    pub children_num: u32,
    /// 上级区划代码
    pub parent_adcode: Option<String>,
}

/// 从 GeoJSON / KML / SHP / ZIP 导入区域列表。
#[tauri::command]
#[specta::specta]
pub async fn area_import(path: String) -> Result<Vec<AreaSpec>, AppError> {
    let pb = PathBuf::from(path);
    tokio::task::spawn_blocking(move || import_area(&pb))
        .await
        .map_err(|e| AppError::internal(e.to_string()))?
        .map_err(AppError::from)
}

/// 校验区域几何并返回顶点统计与外包框。
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)]
pub fn area_validate(area: AreaSpec) -> Result<ValidateReport, AppError> {
    validate_area(&area).map_err(AppError::from)
}

/// 获取指定中国行政区划的直接下级区划列表（含本地磁盘缓存）。
#[tauri::command]
#[specta::specta]
pub async fn region_children(
    state: State<'_, AppState>,
    adcode: String,
) -> Result<Vec<RegionItem>, AppError> {
    let code = adcode.trim();
    if code.eq_ignore_ascii_case(GLOBAL_ADCODE) {
        return Ok(Vec::new());
    }
    validate_adcode(code)?;

    let cache_dir = state.paths.workspace_dir.join("cache").join("regions");
    let file_name = format!("{code}_full.json");
    let url = format!("{DATAV_BASE_URL}/{file_name}");

    let raw = match fetch_or_load_region_json(&state, &cache_dir, &file_name, &url).await {
        Ok(bytes) => bytes,
        Err(err) if err.code == ErrorCode::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };

    let doc: Value = serde_json::from_slice(&raw).map_err(|e| {
        AppError::new(ErrorCode::Parse, "解析行政区划 JSON 失败").with_detail(e.to_string())
    })?;

    let mut items = Vec::new();
    let Some(features) = doc.get("features").and_then(Value::as_array) else {
        return Ok(items);
    };

    for feat in features {
        let Some(props) = feat.get("properties") else {
            continue;
        };
        let name = props
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        let child_code = extract_adcode(props.get("adcode"));
        if name.is_empty() || child_code.is_empty() {
            continue;
        }
        let level = props
            .get("level")
            .and_then(Value::as_str)
            .unwrap_or("district")
            .to_owned();
        let children_num = props
            .get("childrenNum")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(0);
        let parent_adcode = props
            .get("parent")
            .and_then(|p| p.get("adcode"))
            .map(|v| extract_adcode(Some(v)))
            .filter(|s| !s.is_empty());

        let polygons = feat
            .get("geometry")
            .map(extract_geometry_polygons)
            .unwrap_or_default();
        let bbox = compute_polygons_bbox(&polygons);
        let center = parse_lng_lat_pair(props.get("center"))
            .or_else(|| parse_lng_lat_pair(props.get("centroid")))
            .or_else(|| bbox.map(|b| [f64::midpoint(b[0], b[2]), f64::midpoint(b[1], b[3])]))
            .unwrap_or([104.195, 35.861]);
        let resolved_bbox = bbox.unwrap_or([
            center[0] - 0.5,
            center[1] - 0.5,
            center[0] + 0.5,
            center[1] + 0.5,
        ]);

        items.push(RegionItem {
            adcode: child_code,
            name: name.to_owned(),
            level,
            center,
            bbox: resolved_bbox,
            children_num,
            parent_adcode,
        });
    }

    Ok(items)
}

/// 获取全球或中国行政区划的边界几何（支持精确行政边界或外包矩形模式）。
#[tauri::command]
#[specta::specta]
pub async fn region_boundary(
    state: State<'_, AppState>,
    adcode: String,
    bbox_only: bool,
) -> Result<AreaSpec, AppError> {
    let code = adcode.trim();
    if code.eq_ignore_ascii_case(GLOBAL_ADCODE) {
        return Ok(build_global_area());
    }
    validate_adcode(code)?;

    let cache_dir = state.paths.workspace_dir.join("cache").join("regions");
    let file_name = format!("{code}.json");
    let url = format!("{DATAV_BASE_URL}/{file_name}");

    let raw = fetch_or_load_region_json(&state, &cache_dir, &file_name, &url).await?;
    parse_datav_boundary_spec(code, &raw, bbox_only)
}

/// 解析阿里云 DataV GeoAtlas (`areas_v3/bound`) 返回的 GeoJSON 行政区边界。
///
/// DataV GeoAtlas 数据源自高德地图，原生坐标基准为 **GCJ-02**；
/// 如实标记为 `Datum::Gcj02` 后：
/// - 在 GCJ-02 底图（高德 / 谷歌地形与路网 / 腾讯 / 必应中国）上零转换原样对齐；
/// - 在 WGS84 / CGCS2000 底图（谷歌影像 / Esri / 必应全球 / OSM / 天地图 / AWS DEM）上自动精确反算至 WGS84 对齐。
fn parse_datav_boundary_spec(
    code: &str,
    raw: &[u8],
    bbox_only: bool,
) -> Result<AreaSpec, AppError> {
    let doc: Value = serde_json::from_slice(raw).map_err(|e| {
        AppError::new(ErrorCode::Parse, "解析行政区边界失败").with_detail(e.to_string())
    })?;

    let mut polygons = Vec::new();
    let mut name: Option<String> = None;

    if let Some(features) = doc.get("features").and_then(Value::as_array) {
        for feat in features {
            let feat_name = feat
                .get("properties")
                .and_then(|p| p.get("name"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if name.is_none()
                && let Some(n) = feat_name
            {
                name = Some(n.to_owned());
            }
            if let Some(geom) = feat.get("geometry") {
                polygons.extend(extract_geometry_polygons(geom));
            }
        }
    } else if let Some(geom) = doc.get("geometry") {
        name = doc
            .get("properties")
            .and_then(|p| p.get("name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        polygons.extend(extract_geometry_polygons(geom));
    }

    if polygons.is_empty() {
        return Err(AppError::new(
            ErrorCode::GeometryInvalid,
            format!("区划 {code} 不包含有效多边形边界"),
        ));
    }

    let final_polygons = if bbox_only {
        let Some([w, s, e, n]) = compute_polygons_bbox(&polygons) else {
            return Err(AppError::new(
                ErrorCode::GeometryInvalid,
                format!("无法计算区划 {code} 的外包矩形"),
            ));
        };
        vec![vec![vec![[w, s], [e, s], [e, n], [w, n], [w, s]]]]
    } else {
        polygons
    };

    let base_name = name.unwrap_or_else(|| format!("行政区 {code}"));
    let label = if bbox_only {
        format!("{base_name} · 外包矩形")
    } else {
        base_name
    };

    let mut spec = AreaSpec {
        geometry: MultiPolygonDto {
            polygons: final_polygons,
        },
        datum: Datum::Gcj02,
        buffer_tiles: 0,
        label: Some(label),
    };
    normalize_area(&mut spec).map_err(AppError::from)?;
    Ok(spec)
}

fn validate_adcode(code: &str) -> Result<(), AppError> {
    if code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()) {
        Ok(())
    } else {
        Err(AppError::new(
            ErrorCode::InvalidArgument,
            format!("无效的行政区划代码: {code}"),
        ))
    }
}

fn build_global_area() -> AreaSpec {
    AreaSpec {
        geometry: MultiPolygonDto {
            polygons: vec![vec![vec![
                [-180.0, -85.0511],
                [0.0, -85.0511],
                [180.0, -85.0511],
                [180.0, 85.0511],
                [0.0, 85.0511],
                [-180.0, 85.0511],
                [-180.0, -85.0511],
            ]]],
        },
        datum: Datum::Wgs84,
        buffer_tiles: 0,
        label: Some("全球范围".to_owned()),
    }
}

async fn fetch_or_load_region_json(
    state: &AppState,
    cache_dir: &Path,
    file_name: &str,
    url: &str,
) -> Result<Vec<u8>, AppError> {
    let cache_path = cache_dir.join(file_name);
    if let Ok(bytes) = tokio::fs::read(&cache_path).await
        && !bytes.is_empty()
    {
        return Ok(bytes);
    }

    let bytes = state.http.fetch_bytes(url, MAX_REGION_JSON_BYTES).await?;
    let raw = bytes.to_vec();

    if tokio::fs::create_dir_all(cache_dir).await.is_ok() {
        let tmp_path = cache_dir.join(format!("{file_name}.tmp"));
        if tokio::fs::write(&tmp_path, &raw).await.is_ok() {
            let _ = tokio::fs::rename(&tmp_path, &cache_path).await;
        }
    }

    Ok(raw)
}

fn extract_adcode(val: Option<&Value>) -> String {
    match val {
        Some(Value::String(s)) => s.trim().to_owned(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn parse_lng_lat_pair(val: Option<&Value>) -> Option<[f64; 2]> {
    let arr = val?.as_array()?;
    if arr.len() < 2 {
        return None;
    }
    let lng = arr[0].as_f64()?;
    let lat = arr[1].as_f64()?;
    if lng.is_finite() && lat.is_finite() {
        Some([lng, lat])
    } else {
        None
    }
}

fn parse_ring(val: &Value) -> Option<Vec<[f64; 2]>> {
    let arr = val.as_array()?;
    let mut ring = Vec::with_capacity(arr.len() + 1);
    for pt in arr {
        if let Some(pair) = parse_lng_lat_pair(Some(pt)) {
            ring.push(pair);
        }
    }
    if ring.len() < 3 {
        return None;
    }
    if let (Some(&first), Some(&last)) = (ring.first(), ring.last())
        && ((first[0] - last[0]).abs() > 1e-12 || (first[1] - last[1]).abs() > 1e-12)
    {
        ring.push(first);
    }
    if ring.len() >= 4 { Some(ring) } else { None }
}

fn extract_geometry_polygons(geom: &Value) -> Vec<Vec<Vec<[f64; 2]>>> {
    let Some(gtype) = geom.get("type").and_then(Value::as_str) else {
        return Vec::new();
    };
    let Some(coords) = geom.get("coordinates").and_then(Value::as_array) else {
        return Vec::new();
    };

    match gtype {
        "Polygon" => {
            let rings: Vec<Vec<[f64; 2]>> = coords.iter().filter_map(parse_ring).collect();
            if rings.is_empty() {
                Vec::new()
            } else {
                vec![rings]
            }
        }
        "MultiPolygon" => coords
            .iter()
            .filter_map(|poly| {
                let rings: Vec<Vec<[f64; 2]>> =
                    poly.as_array()?.iter().filter_map(parse_ring).collect();
                if rings.is_empty() { None } else { Some(rings) }
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn compute_polygons_bbox(polygons: &[Vec<Vec<[f64; 2]>>]) -> Option<[f64; 4]> {
    let mut min_lng = f64::INFINITY;
    let mut max_lng = f64::NEG_INFINITY;
    let mut min_lat = f64::INFINITY;
    let mut max_lat = f64::NEG_INFINITY;
    let mut has_point = false;

    for poly in polygons {
        for ring in poly {
            for &[lng, lat] in ring {
                if lng.is_finite() && lat.is_finite() {
                    min_lng = min_lng.min(lng);
                    max_lng = max_lng.max(lng);
                    min_lat = min_lat.min(lat);
                    max_lat = max_lat.max(lat);
                    has_point = true;
                }
            }
        }
    }

    if has_point {
        Some([min_lng, min_lat, max_lng, max_lat])
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn datav_boundary_is_tagged_as_gcj02_and_converts_cleanly_to_wgs84() {
        // 取自 DataV 东城区 (110101) 前门箭楼附近真实顶点（原生 GCJ-02）
        let sample = r#"{
          "type": "FeatureCollection",
          "features": [{
            "type": "Feature",
            "properties": { "adcode": 110101, "name": "东城区" },
            "geometry": {
              "type": "Polygon",
              "coordinates": [[
                [116.397602, 39.898674],
                [116.418757, 39.898674],
                [116.418757, 39.917544],
                [116.397602, 39.917544],
                [116.397602, 39.898674]
              ]]
            }
          }]
        }"#
        .as_bytes();

        let spec = parse_datav_boundary_spec("110101", sample, false).expect("parse datav");
        assert_eq!(spec.datum, Datum::Gcj02);
        assert_eq!(spec.label.as_deref(), Some("东城区"));

        // 转换至 WGS84 后，前门箭楼顶点应回到真实 WGS84 坐标 (~116.3914, 39.8973)
        let wgs = smk_geo::convert_multipolygon(&spec.geometry, spec.datum, Datum::Wgs84);
        let qianmen_wgs = wgs.polygons[0][0][0];
        assert!((qianmen_wgs[0] - 116.3914).abs() < 0.001);
        assert!((qianmen_wgs[1] - 39.8973).abs() < 0.001);

        // 保持在 GCJ-02 底图上时应零偏移原样输出
        let gcj = smk_geo::convert_multipolygon(&spec.geometry, spec.datum, Datum::Gcj02);
        assert_eq!(gcj.polygons[0][0][0], [116.397602, 39.898674]);

        // 外包矩形模式同样标记为 GCJ-02
        let bbox_spec = parse_datav_boundary_spec("110101", sample, true).expect("parse bbox");
        assert_eq!(bbox_spec.datum, Datum::Gcj02);
        assert_eq!(bbox_spec.label.as_deref(), Some("东城区 · 外包矩形"));
    }

    #[test]
    fn global_boundary_remains_wgs84() {
        let global = build_global_area();
        assert_eq!(global.datum, Datum::Wgs84);
    }
}
