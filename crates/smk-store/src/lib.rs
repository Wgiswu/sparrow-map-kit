//! Catalog SQLite（设置、任务、数据集、图源）、引导路径配置与 MBTiles 存储。

pub mod bootstrap;
pub mod catalog;
pub mod error;
pub mod mbtiles;

pub use bootstrap::{AppPaths, BootstrapConfig, load_or_init_paths, set_workspace_dir};
pub use catalog::Catalog;
pub use error::StoreError;
pub use mbtiles::{
    Committed, FailedTileRecord, FinalMeta, InitMeta, MbtilesMode, MbtilesReader, MbtilesWriter,
    TileKey, TileWrite, WriterMsg, create_mbtiles, finalize_mbtiles_metadata, format_xxh3_hex,
    open_mbtiles_reader, open_mbtiles_writer, xxh3_hash128,
};
