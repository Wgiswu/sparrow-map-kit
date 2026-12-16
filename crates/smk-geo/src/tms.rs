//! 瓦片矩阵集（TileMatrixSet）抽象。

use crate::consts::MAX_MERC;
use crate::error::GeoError;
use crate::grid::GridSpec;
use crate::mercator::lnglat_to_merc;
use crate::tile::tile_bounds_lnglat;
use crate::types::{LngLat, TileCoord, TmsId};

/// 瓦片矩阵集描述符。
#[derive(Debug, Clone, Copy)]
pub struct TileMatrixSet {
    /// TMS 标识
    pub id: TmsId,
}

static WEB_MERCATOR_TMS: TileMatrixSet = TileMatrixSet {
    id: TmsId::WebMercatorQuad,
};
static WORLD_CRS84_TMS: TileMatrixSet = TileMatrixSet {
    id: TmsId::WorldCrs84Quad,
};
static BAIDU_MERCATOR_TMS: TileMatrixSet = TileMatrixSet {
    id: TmsId::BaiduMercator,
};

impl TileMatrixSet {
    /// 获取静态 TMS 实例。
    #[must_use]
    pub fn get(id: TmsId) -> &'static Self {
        match id {
            TmsId::WebMercatorQuad => &WEB_MERCATOR_TMS,
            TmsId::WorldCrs84Quad => &WORLD_CRS84_TMS,
            TmsId::BaiduMercator => &BAIDU_MERCATOR_TMS,
        }
    }

    /// 获取指定缩放级别的规则网格参数。
    pub fn grid(&self, z: u8) -> Result<GridSpec, GeoError> {
        if z > 24 {
            return Err(GeoError::InvalidArgument(format!(
                "缩放级别 {z} 超出范围 (0..=24)"
            )));
        }
        match self.id {
            TmsId::WebMercatorQuad => Ok(GridSpec::web_mercator(z)),
            TmsId::WorldCrs84Quad => Ok(GridSpec::world_crs84(z)),
            TmsId::BaiduMercator => Err(GeoError::Unsupported(
                "BaiduMercator 网格将在后续里程碑支持".to_owned(),
            )),
        }
    }

    /// 将 WGS84/目标基准经纬度投影到该 TMS 使用的平面坐标系。
    pub fn project(&self, p: LngLat) -> Result<(f64, f64), GeoError> {
        match self.id {
            TmsId::WebMercatorQuad => Ok(lnglat_to_merc(p)),
            TmsId::WorldCrs84Quad => Ok((p.lng.clamp(-180.0, 180.0), p.lat.clamp(-90.0, 90.0))),
            TmsId::BaiduMercator => Err(GeoError::Unsupported(
                "BaiduMercator 网格将在后续里程碑支持".to_owned(),
            )),
        }
    }

    /// 计算该 TMS 下指定瓦片的经纬度外包框 `[w, s, e, n]`。
    pub fn tile_bounds_lnglat(&self, t: TileCoord) -> Result<[f64; 4], GeoError> {
        match self.id {
            TmsId::WebMercatorQuad => Ok(tile_bounds_lnglat(t)),
            TmsId::WorldCrs84Quad => {
                let g = GridSpec::world_crs84(t.z);
                let w = g.origin_x + f64::from(t.x) * g.cell_w;
                let e = w + g.cell_w;
                let n = g.origin_y - f64::from(t.y) * g.cell_h;
                let s = n - g.cell_h;
                Ok([w, s, e, n])
            }
            TmsId::BaiduMercator => Err(GeoError::Unsupported(
                "BaiduMercator 网格将在后续里程碑支持".to_owned(),
            )),
        }
    }

    /// 返回该 TMS 在投影坐标下的最大范围 `[minx, miny, maxx, maxy]`。
    pub fn crs_bounds(&self) -> Result<[f64; 4], GeoError> {
        match self.id {
            TmsId::WebMercatorQuad => Ok([-MAX_MERC, -MAX_MERC, MAX_MERC, MAX_MERC]),
            TmsId::WorldCrs84Quad => Ok([-180.0, -90.0, 180.0, 90.0]),
            TmsId::BaiduMercator => Err(GeoError::Unsupported(
                "BaiduMercator 网格将在后续里程碑支持".to_owned(),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_crs84_z1_origin_center() {
        let tms = TileMatrixSet::get(TmsId::WorldCrs84Quad);
        let grid = tms.grid(1).expect("z1 grid");
        let (x, y) = tms.project(LngLat { lng: 0.0, lat: 0.0 }).expect("project");
        let (fx, fy) = grid.to_frac(x, y);
        assert!((fx - 2.0).abs() < 1e-12);
        assert!((fy - 1.0).abs() < 1e-12);
    }

    #[test]
    fn baidu_returns_unsupported() {
        let tms = TileMatrixSet::get(TmsId::BaiduMercator);
        assert!(matches!(tms.grid(10), Err(GeoError::Unsupported(_))));
    }
}
