//! Web Mercator（EPSG:3857）与经纬度（EPSG:4326）互转。

use crate::consts::{EARTH_R, MAX_LAT, MAX_MERC};
use crate::types::LngLat;

/// 经纬度转 Web Mercator 米制坐标，纬度先截断到 `±MAX_LAT`。
#[must_use]
pub fn lnglat_to_merc(p: LngLat) -> (f64, f64) {
    let lng = p.lng.clamp(-180.0, 180.0);
    let lat = p.lat.clamp(-MAX_LAT, MAX_LAT);
    let x = EARTH_R * lng.to_radians();
    let lat_rad = lat.to_radians();
    let y = EARTH_R * ((std::f64::consts::FRAC_PI_4 + lat_rad * 0.5).tan()).ln();
    (x, y)
}

/// Web Mercator 米制坐标转经纬度。
#[must_use]
pub fn merc_to_lnglat(x: f64, y: f64) -> LngLat {
    let x = x.clamp(-MAX_MERC, MAX_MERC);
    let y = y.clamp(-MAX_MERC, MAX_MERC);
    let lng = (x / EARTH_R).to_degrees();
    let lat = (2.0 * (y / EARTH_R).exp().atan() - std::f64::consts::FRAC_PI_2).to_degrees();
    LngLat { lng, lat }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn origin_and_extremes() {
        let (x, y) = lnglat_to_merc(LngLat { lng: 0.0, lat: 0.0 });
        assert!(x.abs() < 1e-9 && y.abs() < 1e-9);

        let (x, y) = lnglat_to_merc(LngLat {
            lng: -180.0,
            lat: MAX_LAT,
        });
        assert!((x + MAX_MERC).abs() < 1e-6);
        assert!((y - MAX_MERC).abs() < 1e-6);
    }

    proptest! {
        #[test]
        fn mercator_roundtrip(lng in -180.0f64..=180.0, lat in -85.0f64..=85.0) {
            let (x, y) = lnglat_to_merc(LngLat { lng, lat });
            let p2 = merc_to_lnglat(x, y);
            prop_assert!((p2.lng - lng).abs() < 1e-9);
            prop_assert!((p2.lat - lat).abs() < 1e-9);
        }
    }
}
