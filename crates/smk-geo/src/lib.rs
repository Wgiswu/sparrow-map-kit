//! 坐标投影、瓦片数学、GCJ-02/BD-09 转换、区域导入校验与扫描线覆盖算法。

pub mod area;
pub mod consts;
pub mod cover;
pub mod datum;
pub mod error;
pub mod grid;
pub mod mercator;
pub mod quadkey;
pub mod tile;
pub mod tms;
pub mod types;

pub use consts::{EARTH_R, MAX_LAT, MAX_MERC};
pub use cover::{cover_area, cover_area_zooms, cover_frac};
pub use datum::{
    bd09_to_gcj02, convert, convert_multipolygon, gcj02_to_bd09, gcj02_to_wgs84, out_of_china,
    wgs84_to_gcj02,
};
pub use error::GeoError;
pub use grid::GridSpec;
pub use mercator::{lnglat_to_merc, merc_to_lnglat};
pub use quadkey::{from_quadkey, quadkey};
pub use tile::{lnglat_to_tile_frac, tile_bounds_lnglat, tile_bounds_merc, tile_of, tms_row};
pub use tms::TileMatrixSet;
pub use types::{AreaSpec, LngLat, MultiPolygonDto, RowSpans, TileCoord, TmsId};
