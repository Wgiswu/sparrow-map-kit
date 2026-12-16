//! 图源定义与注册表、凭据存储、缩放规格解析、下载估算、数据集管理、纳管导入、大图拼接导出与瓦片下载作业。

pub mod creds;
pub mod datasets;
pub mod dir_store;
pub mod download;
pub mod estimate;
pub mod export;
pub mod import;
pub mod sources;
pub mod tile_layout;
pub mod zoom_spec;

pub use creds::{CredStore, CredentialStatus};
pub use datasets::{
    DatasetInfo, DatasetKind, delete_dataset, delete_dataset_with_options, get_dataset,
    insert_dataset, list_datasets,
};
pub use dir_store::{TileOutputFormat, TileStorageMode};
pub use download::{
    DownloadOptions, TileDeps, TileDownloadJob, TileTaskSpec, register_tile_job, retry_failed_task,
};
pub use estimate::{EstimateCache, EstimateResult, ZoomEstimate, cover_estimate};
pub use export::{
    DEM_NODATA, DemEncoding, ExportCheck, ExportDeps, GcjCorrection, MosaicExportJob,
    MosaicExportSpec, MosaicFormat, TerrainExportCheck, TerrainExportJob, TerrainExportSpec,
    dataset_tile_zooms, export_mosaic_check, export_terrain_check, register_export_job,
};
pub use import::{
    import_directory_dataset, import_mbtiles_dataset, import_terrain_dataset,
    preview_directory_dataset,
};
pub use sources::{
    BUILTIN, SourceAuth, SourceDef, SourceEmpty, SourceError, SourceFormat, SourceInfo, SourceKind,
    SourceLimits, SourceRegistry, SourceTestResult, UrlTemplate,
};
pub use tile_layout::{DirPreviewResult, DirTileResolver, TileDirLayout, preview_tile_directory};
pub use zoom_spec::parse_zoom_spec;
