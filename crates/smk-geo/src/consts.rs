//! 地理投影与瓦片数学常量。

/// WGS84 Web Mercator 球面半径（米）。
pub const EARTH_R: f64 = 6_378_137.0;

/// Web Mercator 半周长（米）。
pub const MAX_MERC: f64 = std::f64::consts::PI * EARTH_R;

/// Web Mercator 最大有效纬度（度）。
pub const MAX_LAT: f64 = 85.051_128_779_806_59;
