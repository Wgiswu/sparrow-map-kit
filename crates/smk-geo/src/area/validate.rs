//! 区域几何校验与规范化。

use crate::datum;
use crate::error::GeoError;
use crate::types::AreaSpec;
use serde::{Deserialize, Serialize};
use smk_core::Datum;

/// 区域校验结果报告。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct ValidateReport {
    /// 是否通过校验
    pub ok: bool,
    /// 总顶点数
    pub vertex_count: usize,
    /// WGS84 下的外包框 `[w, s, e, n]`
    pub bbox_wgs84: [f64; 4],
    /// 告警列表
    pub warnings: Vec<String>,
}

/// 校验区域并返回报告（不修改入参）。
pub fn validate(area: &AreaSpec) -> Result<ValidateReport, GeoError> {
    let mut cloned = area.clone();
    normalize_area(&mut cloned)
}

/// 规范化区域（闭合环、去重、丢弃退化环、截断 `buffer_tiles`）并执行校验。
pub fn normalize_area(area: &mut AreaSpec) -> Result<ValidateReport, GeoError> {
    let mut warnings = Vec::new();

    if area.buffer_tiles > 8 {
        area.buffer_tiles = 8;
        warnings.push("外扩瓦片圈数超过上限 8，已截断为 8".to_owned());
    }

    let mut cleaned_polys = Vec::with_capacity(area.geometry.polygons.len());
    let mut vertex_count = 0usize;
    let mut min_lng = f64::INFINITY;
    let mut max_lng = f64::NEG_INFINITY;
    let mut min_lat = f64::INFINITY;
    let mut max_lat = f64::NEG_INFINITY;

    for (p_idx, rings) in area.geometry.polygons.iter().enumerate() {
        let mut cleaned_rings = Vec::new();
        for (r_idx, ring) in rings.iter().enumerate() {
            let mut deduped: Vec<[f64; 2]> = Vec::with_capacity(ring.len() + 1);
            for &[lng, lat] in ring {
                if !lng.is_finite() || !lat.is_finite() {
                    return Err(GeoError::GeometryInvalid("坐标包含非有限数值".to_owned()));
                }
                if !(-180.0..=180.0).contains(&lng) || !(-90.0..=90.0).contains(&lat) {
                    return Err(GeoError::GeometryInvalid(format!(
                        "坐标越界: [{lng}, {lat}]"
                    )));
                }
                if deduped.last().is_some_and(|prev| {
                    (prev[0] - lng).abs() < 1e-12 && (prev[1] - lat).abs() < 1e-12
                }) {
                    continue;
                }
                deduped.push([lng, lat]);
            }

            if let (Some(&first), Some(&last)) = (deduped.first(), deduped.last())
                && ((first[0] - last[0]).abs() > 1e-12 || (first[1] - last[1]).abs() > 1e-12)
            {
                deduped.push(first);
            }

            if deduped.len() < 4 {
                warnings.push(format!(
                    "第 {} 个多边形的第 {} 个环闭合后不足 4 个点，已丢弃",
                    p_idx + 1,
                    r_idx + 1
                ));
                continue;
            }

            vertex_count += deduped.len();
            let mut prev_wgs: Option<crate::types::LngLat> = None;
            for &[lng, lat] in &deduped {
                let wgs =
                    datum::convert(crate::types::LngLat { lng, lat }, area.datum, Datum::Wgs84);
                if let Some(prev) = prev_wgs
                    && (wgs.lng - prev.lng).abs() > 180.0
                {
                    return Err(GeoError::GeometryInvalid(
                        "暂不支持跨越 180° 经线的区域".to_owned(),
                    ));
                }
                prev_wgs = Some(wgs);
                min_lng = min_lng.min(wgs.lng);
                max_lng = max_lng.max(wgs.lng);
                min_lat = min_lat.min(wgs.lat);
                max_lat = max_lat.max(wgs.lat);
            }
            cleaned_rings.push(deduped);
        }

        if !cleaned_rings.is_empty() {
            cleaned_polys.push(cleaned_rings);
        }
    }

    if cleaned_polys.is_empty() {
        return Err(GeoError::GeometryInvalid(
            "区域不包含有效的多边形环".to_owned(),
        ));
    }

    if vertex_count > 100_000 {
        warnings.push("顶点过多，计算可能变慢".to_owned());
    }

    area.geometry.polygons = cleaned_polys;

    Ok(ValidateReport {
        ok: true,
        vertex_count,
        bbox_wgs84: [min_lng, min_lat, max_lng, max_lat],
        warnings,
    })
}
