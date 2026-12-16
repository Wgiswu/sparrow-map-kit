//! 区域文件导入与几何校验。

pub mod geojson;
pub mod kml;
pub mod shp;
pub mod validate;

pub use validate::{ValidateReport, normalize_area, validate};

use crate::error::GeoError;
use crate::types::AreaSpec;
use std::path::Path;

/// 根据文件扩展名导入区域定义（支持 `.geojson` / `.json` / `.kml` / `.shp` / `.zip`）。
pub fn import(path: &Path) -> Result<Vec<AreaSpec>, GeoError> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    match ext.as_str() {
        "geojson" | "json" => geojson::import_geojson(path),
        "kml" => kml::import_kml(path),
        "shp" => shp::import_shp(path),
        "zip" => shp::import_zip(path),
        other => Err(GeoError::Unsupported(format!(
            "不支持的区域文件格式: .{other}"
        ))),
    }
}
