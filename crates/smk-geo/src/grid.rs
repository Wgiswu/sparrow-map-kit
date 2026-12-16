//! 通用规则网格规范。覆盖算法只依赖连续网格坐标，与 CRS 解耦。

use crate::consts::MAX_MERC;

/// 规则二维网格（左上角原点，y 轴向下）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridSpec {
    /// 左上角 X 坐标
    pub origin_x: f64,
    /// 左上角 Y 坐标
    pub origin_y: f64,
    /// 单个格子的宽度
    pub cell_w: f64,
    /// 单个格子的高度
    pub cell_h: f64,
    /// 总列数
    pub cols: u32,
    /// 总行数
    pub rows: u32,
}

impl GridSpec {
    /// 构造指定级别的 WebMercatorQuad 网格。
    #[must_use]
    pub fn web_mercator(z: u8) -> Self {
        let n = 1u32 << z;
        let cell = (2.0 * MAX_MERC) / f64::from(n);
        Self {
            origin_x: -MAX_MERC,
            origin_y: MAX_MERC,
            cell_w: cell,
            cell_h: cell,
            cols: n,
            rows: n,
        }
    }

    /// 构造指定级别的 WorldCRS84Quad（EPSG:4326）网格。
    #[must_use]
    pub fn world_crs84(z: u8) -> Self {
        let rows = 1u32 << z;
        let cols = rows.saturating_mul(2);
        let cell = 180.0 / f64::from(rows);
        Self {
            origin_x: -180.0,
            origin_y: 90.0,
            cell_w: cell,
            cell_h: cell,
            cols,
            rows,
        }
    }

    /// 将 CRS 坐标转换为连续网格坐标 `(fx, fy)`（y 轴向下）。
    #[must_use]
    pub fn to_frac(&self, x: f64, y: f64) -> (f64, f64) {
        (
            (x - self.origin_x) / self.cell_w,
            (self.origin_y - y) / self.cell_h,
        )
    }
}
