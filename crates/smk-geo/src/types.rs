//! `smk-geo` 核心领域 DTO 类型。

use serde::{Deserialize, Serialize};
use smallvec::SmallVec;
use smk_core::Datum;
use std::ops::Range;

/// 经纬度坐标（经度在前，纬度在后）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LngLat {
    /// 经度（度）
    pub lng: f64,
    /// 纬度（度）
    pub lat: f64,
}

/// XYZ 瓦片坐标（y 轴向下）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct TileCoord {
    /// 缩放级别
    pub z: u8,
    /// 列号
    pub x: u32,
    /// 行号（XYZ，y 轴向下）
    pub y: u32,
}

/// IPC 和存储共用的多边形表示（GeoJSON MultiPolygon 坐标部分）。
/// `polygons[i][0]` 为外环，其余为孔洞；坐标为 `[lng, lat]`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct MultiPolygonDto {
    /// 多边形列表
    pub polygons: Vec<Vec<Vec<[f64; 2]>>>,
}

/// 下载或导出任务使用的区域定义。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct AreaSpec {
    /// 多边形几何
    pub geometry: MultiPolygonDto,
    /// 坐标所在的大地基准
    pub datum: Datum,
    /// 外扩瓦片圈数（默认 0）
    #[serde(default)]
    pub buffer_tiles: u8,
    /// 可选区域标签
    pub label: Option<String>,
}

/// 瓦片矩阵集标识。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum TmsId {
    /// EPSG:3857 标准 Web Mercator 网格
    WebMercatorQuad,
    /// EPSG:4326 经纬度网格
    #[serde(alias = "WorldCRS84Quad")]
    WorldCrs84Quad,
    /// 百度墨卡托网格（M3 实现）
    BaiduMercator,
}

/// 稀疏行区间覆盖结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowSpans {
    /// 缩放级别
    pub z: u8,
    /// 有序非空行：`(y, [x_start..x_end))`
    pub rows: Vec<(u32, SmallVec<[Range<u32>; 2]>)>,
    /// 覆盖瓦片总数
    pub count: u64,
    /// `prefix[i]` 为 `rows[0..i]` 的瓦片总数（用于 O(log R) 下标/坐标互转）
    pub prefix: Vec<u64>,
}
