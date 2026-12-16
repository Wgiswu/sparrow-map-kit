//! WebMercatorQuad 瓦片坐标与边界计算。

use crate::consts::{MAX_LAT, MAX_MERC};
use crate::mercator::merc_to_lnglat;
use crate::types::{LngLat, TileCoord};

/// 连续瓦片坐标（WebMercatorQuad，y 轴向下）。
#[must_use]
pub fn lnglat_to_tile_frac(p: LngLat, z: u8) -> (f64, f64) {
    let n = f64::from(1u32 << z);
    let lng = p.lng.clamp(-180.0, 180.0);
    let lat = p.lat.clamp(-MAX_LAT, MAX_LAT);
    let fx = (lng + 180.0) / 360.0 * n;
    let lat_rad = lat.to_radians();
    let fy = (1.0 - (lat_rad.tan() + 1.0 / lat_rad.cos()).ln() / std::f64::consts::PI) * 0.5 * n;
    (fx, fy)
}

/// 经纬度所在的离散 XYZ 瓦片（floor 后截断到 `[0, 2^z - 1]`）。
#[must_use]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn tile_of(p: LngLat, z: u8) -> TileCoord {
    let (fx, fy) = lnglat_to_tile_frac(p, z);
    let max_idx = (1u32 << z).saturating_sub(1);
    let x = (fx.floor() as i64).clamp(0, i64::from(max_idx)) as u32;
    let y = (fy.floor() as i64).clamp(0, i64::from(max_idx)) as u32;
    TileCoord { z, x, y }
}

/// 瓦片的 Web Mercator 范围 `[minx, miny, maxx, maxy]`。
#[must_use]
pub fn tile_bounds_merc(t: TileCoord) -> [f64; 4] {
    let n = f64::from(1u32 << t.z);
    let size = (2.0 * MAX_MERC) / n;
    let minx = -MAX_MERC + f64::from(t.x) * size;
    let maxx = minx + size;
    let maxy = MAX_MERC - f64::from(t.y) * size;
    let miny = maxy - size;
    [minx, miny, maxx, maxy]
}

/// 瓦片的 WGS84 经纬度范围 `[w, s, e, n]`。
#[must_use]
pub fn tile_bounds_lnglat(t: TileCoord) -> [f64; 4] {
    let [minx, miny, maxx, maxy] = tile_bounds_merc(t);
    let sw = merc_to_lnglat(minx, miny);
    let ne = merc_to_lnglat(maxx, maxy);
    [sw.lng, sw.lat, ne.lng, ne.lat]
}

/// XYZ 行号转 TMS 行号（`(1 << z) - 1 - y`）。
#[must_use]
pub fn tms_row(t: TileCoord) -> u32 {
    let n = 1u32 << t.z;
    n.saturating_sub(1).saturating_sub(t.y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn known_vectors() {
        let (fx, fy) = lnglat_to_tile_frac(LngLat { lng: 0.0, lat: 0.0 }, 1);
        assert!((fx - 1.0).abs() < 1e-12);
        assert!((fy - 1.0).abs() < 1e-12);

        for z in [0u8, 1, 5, 12, 18] {
            let (fx0, fy0) = lnglat_to_tile_frac(
                LngLat {
                    lng: -180.0,
                    lat: MAX_LAT,
                },
                z,
            );
            assert!(fx0.abs() < 1e-9);
            assert!(fy0.abs() < 1e-9);

            let n = f64::from(1u32 << z);
            let (fx1, fy1) = lnglat_to_tile_frac(
                LngLat {
                    lng: 180.0,
                    lat: -MAX_LAT,
                },
                z,
            );
            assert!((fx1 - n).abs() < 1e-9);
            assert!((fy1 - n).abs() < 1e-9);
        }

        let b = tile_bounds_merc(TileCoord { z: 1, x: 0, y: 0 });
        assert!((b[0] + MAX_MERC).abs() < 1e-6);
        assert!(b[1].abs() < 1e-6);
        assert!(b[2].abs() < 1e-6);
        assert!((b[3] - MAX_MERC).abs() < 1e-6);
    }

    proptest! {
        #[test]
        fn tile_of_bounds_contains_point(
            lng in -179.999f64..179.999,
            lat in -85.0f64..85.0,
            z in 0u8..=18
        ) {
            let p = LngLat { lng, lat };
            let t = tile_of(p, z);
            let [w, s, e, n] = tile_bounds_lnglat(t);
            prop_assert!(p.lng >= w - 1e-9 && p.lng <= e + 1e-9);
            prop_assert!(p.lat >= s - 1e-9 && p.lat <= n + 1e-9);
        }
    }
}
