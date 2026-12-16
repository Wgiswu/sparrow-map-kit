//! WGS84 / CGCS2000 / GCJ-02 / BD-09 大地坐标基准转换。

use crate::types::{LngLat, MultiPolygonDto};
use smk_core::Datum;
use std::f64::consts::PI;

const A: f64 = 6_378_245.0;
const EE: f64 = 0.006_693_421_622_965_943;
const X_PI: f64 = PI * 3000.0 / 180.0;

/// 判断点是否在中国境外；中国境外不做偏移。
#[must_use]
pub fn out_of_china(p: LngLat) -> bool {
    p.lng < 72.004 || p.lng > 137.8347 || p.lat < 0.8293 || p.lat > 55.8271
}

fn transform_lat(x: f64, y: f64) -> f64 {
    let mut ret = -100.0 + 2.0 * x + 3.0 * y + 0.2 * y * y + 0.1 * x * y + 0.2 * x.abs().sqrt();
    ret += (20.0 * (6.0 * x * PI).sin() + 20.0 * (2.0 * x * PI).sin()) * 2.0 / 3.0;
    ret += (20.0 * (y * PI).sin() + 40.0 * (y / 3.0 * PI).sin()) * 2.0 / 3.0;
    ret += (160.0 * (y / 12.0 * PI).sin() + 320.0 * (y * PI / 30.0).sin()) * 2.0 / 3.0;
    ret
}

fn transform_lon(x: f64, y: f64) -> f64 {
    let mut ret = 300.0 + x + 2.0 * y + 0.1 * x * x + 0.1 * x * y + 0.1 * x.abs().sqrt();
    ret += (20.0 * (6.0 * x * PI).sin() + 20.0 * (2.0 * x * PI).sin()) * 2.0 / 3.0;
    ret += (20.0 * (x * PI).sin() + 40.0 * (x / 3.0 * PI).sin()) * 2.0 / 3.0;
    ret += (150.0 * (x / 12.0 * PI).sin() + 300.0 * (x / 30.0 * PI).sin()) * 2.0 / 3.0;
    ret
}

/// WGS84 转 GCJ-02。
#[must_use]
pub fn wgs84_to_gcj02(p: LngLat) -> LngLat {
    if out_of_china(p) {
        return p;
    }
    let dlat = transform_lat(p.lng - 105.0, p.lat - 35.0);
    let dlng = transform_lon(p.lng - 105.0, p.lat - 35.0);
    let rad_lat = p.lat / 180.0 * PI;
    let mut magic = rad_lat.sin();
    magic = 1.0 - EE * magic * magic;
    let sqrt_magic = magic.sqrt();
    let dlat = (dlat * 180.0) / ((A * (1.0 - EE)) / (magic * sqrt_magic) * PI);
    let dlng = (dlng * 180.0) / (A / sqrt_magic * rad_lat.cos() * PI);
    LngLat {
        lng: p.lng + dlng,
        lat: p.lat + dlat,
    }
}

/// GCJ-02 转 WGS84（迭代精确反算，精度 < 1e-10 度）。
#[must_use]
pub fn gcj02_to_wgs84(p: LngLat) -> LngLat {
    if out_of_china(p) {
        return p;
    }
    let mut g = p;
    for _ in 0..30 {
        let est = wgs84_to_gcj02(g);
        let dlng = est.lng - p.lng;
        let dlat = est.lat - p.lat;
        g.lng -= dlng;
        g.lat -= dlat;
        if dlng.abs() < 1e-10 && dlat.abs() < 1e-10 {
            break;
        }
    }
    g
}

/// GCJ-02 转 BD-09。
#[must_use]
pub fn gcj02_to_bd09(p: LngLat) -> LngLat {
    if out_of_china(p) {
        return p;
    }
    let z = (p.lng * p.lng + p.lat * p.lat).sqrt() + 0.00002 * (p.lat * X_PI).sin();
    let theta = p.lat.atan2(p.lng) + 0.000003 * (p.lng * X_PI).cos();
    LngLat {
        lng: z * theta.cos() + 0.0065,
        lat: z * theta.sin() + 0.006,
    }
}

/// BD-09 转 GCJ-02（标准初值 + 迭代精确反算）。
#[must_use]
pub fn bd09_to_gcj02(p: LngLat) -> LngLat {
    if out_of_china(p) {
        return p;
    }
    let x = p.lng - 0.0065;
    let y = p.lat - 0.006;
    let z = (x * x + y * y).sqrt() - 0.00002 * (y * X_PI).sin();
    let theta = y.atan2(x) - 0.000003 * (x * X_PI).cos();
    let mut g = LngLat {
        lng: z * theta.cos(),
        lat: z * theta.sin(),
    };
    for _ in 0..10 {
        let est = gcj02_to_bd09(g);
        let dlng = est.lng - p.lng;
        let dlat = est.lat - p.lat;
        g.lng -= dlng;
        g.lat -= dlat;
        if dlng.abs() < 1e-12 && dlat.abs() < 1e-12 {
            break;
        }
    }
    g
}

fn normalize_datum(d: Datum) -> Datum {
    match d {
        Datum::Cgcs2000 => Datum::Wgs84,
        other => other,
    }
}

/// 任意两种基准间转换（CGCS2000 视为 WGS84；必要时以 GCJ02 为桥梁）。
#[must_use]
pub fn convert(p: LngLat, from: Datum, to: Datum) -> LngLat {
    let from = normalize_datum(from);
    let to = normalize_datum(to);
    if from == to {
        return p;
    }
    match (from, to) {
        (Datum::Wgs84, Datum::Gcj02) => wgs84_to_gcj02(p),
        (Datum::Gcj02, Datum::Wgs84) => gcj02_to_wgs84(p),
        (Datum::Gcj02, Datum::Bd09) => gcj02_to_bd09(p),
        (Datum::Bd09, Datum::Gcj02) => bd09_to_gcj02(p),
        (Datum::Wgs84, Datum::Bd09) => gcj02_to_bd09(wgs84_to_gcj02(p)),
        (Datum::Bd09, Datum::Wgs84) => gcj02_to_wgs84(bd09_to_gcj02(p)),
        _ => p,
    }
}

/// 对整个 `MultiPolygonDto` 执行坐标基准转换。
#[must_use]
pub fn convert_multipolygon(mp: &MultiPolygonDto, from: Datum, to: Datum) -> MultiPolygonDto {
    if normalize_datum(from) == normalize_datum(to) {
        return mp.clone();
    }
    let polygons = mp
        .polygons
        .iter()
        .map(|rings| {
            rings
                .iter()
                .map(|ring| {
                    ring.iter()
                        .map(|&[lng, lat]| {
                            let c = convert(LngLat { lng, lat }, from, to);
                            [c.lng, c.lat]
                        })
                        .collect()
                })
                .collect()
        })
        .collect();
    MultiPolygonDto { polygons }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn haversine_m(a: LngLat, b: LngLat) -> f64 {
        const R: f64 = 6_371_000.0;
        let dlat = (b.lat - a.lat).to_radians();
        let dlng = (b.lng - a.lng).to_radians();
        let lat1 = a.lat.to_radians();
        let lat2 = b.lat.to_radians();
        let h = (dlat * 0.5).sin().powi(2) + lat1.cos() * lat2.cos() * (dlng * 0.5).sin().powi(2);
        2.0 * R * h.sqrt().asin()
    }

    #[test]
    fn outside_china_is_unchanged() {
        let tokyo = LngLat {
            lng: 139.767,
            lat: 35.681,
        };
        assert_eq!(wgs84_to_gcj02(tokyo), tokyo);
        assert_eq!(gcj02_to_bd09(tokyo), tokyo);
    }

    #[test]
    fn beijing_offset_within_expected_range() {
        let bj = LngLat {
            lng: 116.397,
            lat: 39.909,
        };
        let gcj = wgs84_to_gcj02(bj);
        let dist = haversine_m(bj, gcj);
        assert!(
            (100.0..=700.0).contains(&dist),
            "unexpected Beijing offset {dist}m"
        );
    }

    #[test]
    fn china_grid_roundtrip_accuracy() {
        for i in 0..50 {
            for j in 0..40 {
                let lng = 75.0 + f64::from(i) * 1.1;
                let lat = 18.0 + f64::from(j) * 0.9;
                let p = LngLat { lng, lat };
                let gcj = wgs84_to_gcj02(p);
                let back = gcj02_to_wgs84(gcj);
                assert!((back.lng - p.lng).abs() < 1e-9);
                assert!((back.lat - p.lat).abs() < 1e-9);

                let bd = gcj02_to_bd09(gcj);
                let gcj2 = bd09_to_gcj02(bd);
                assert!((gcj2.lng - gcj.lng).abs() < 1e-6);
                assert!((gcj2.lat - gcj.lat).abs() < 1e-6);
            }
        }
    }
}
