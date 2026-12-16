//! 数据集查询、外部纳管导入、缩放探测与删除命令。

use crate::state::AppState;
use serde::Serialize;
use smk_core::{AppError, Datum};
use smk_tiles::{
    DatasetInfo, DatasetKind, DirPreviewResult, TileDirLayout,
    dataset_tile_zooms as inspect_tile_zooms, delete_dataset_with_options, get_dataset,
    import_directory_dataset, import_mbtiles_dataset, import_terrain_dataset, list_datasets,
    preview_directory_dataset,
};
use std::path::PathBuf;
use tauri::State;

/// 数据集可用缩放级别与内嵌区域摘要。
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DatasetZoomInfo {
    /// 实际存在的缩放级别列表（升序）
    pub zooms: Vec<u8>,
    /// 是否包含内嵌行政区/多边形边界（可用于拼接导出裁剪）
    pub has_embedded_area: bool,
}

/// 列出数据集。
#[tauri::command]
#[specta::specta]
pub async fn dataset_list(
    state: State<'_, AppState>,
    kind: Option<DatasetKind>,
) -> Result<Vec<DatasetInfo>, AppError> {
    list_datasets(&state.catalog, kind).await
}

/// 查询单个数据集详情。
#[tauri::command]
#[specta::specta]
pub async fn dataset_info(state: State<'_, AppState>, id: String) -> Result<DatasetInfo, AppError> {
    get_dataset(&state.catalog, &id).await
}

/// 探测数据集实际存在的缩放级别与内嵌裁剪区域。
#[tauri::command]
#[specta::specta]
pub async fn dataset_tile_zooms(
    state: State<'_, AppState>,
    id: String,
) -> Result<DatasetZoomInfo, AppError> {
    let (zooms, has_embedded_area) = inspect_tile_zooms(&state.catalog, &id).await?;
    Ok(DatasetZoomInfo {
        zooms,
        has_embedded_area,
    })
}

/// 零拷贝纳管已有 `.mbtiles` 文件为离线数据集。
#[tauri::command]
#[specta::specta]
pub async fn dataset_import_mbtiles(
    state: State<'_, AppState>,
    path: String,
    title: Option<String>,
    datum: Option<Datum>,
) -> Result<DatasetInfo, AppError> {
    let info = import_mbtiles_dataset(&state.catalog, PathBuf::from(path), title, datum).await?;
    state.readers.invalidate(&info.id);
    Ok(info)
}

/// 快速探测散文件瓦片目录的结构（ZXY / ZYX / TMS / ArcGIS L/R/C）与推算空间范围，不写库。
#[tauri::command]
#[specta::specta]
pub async fn dataset_preview_dir(
    path: String,
    layout: Option<TileDirLayout>,
) -> Result<DirPreviewResult, AppError> {
    preview_directory_dataset(PathBuf::from(path), layout).await
}

/// 零拷贝纳管已有散文件瓦片目录为离线数据集（兼容 ZXY / ZYX / TMS / ArcGIS L/R/C）。
#[tauri::command]
#[specta::specta]
pub async fn dataset_import_dir(
    state: State<'_, AppState>,
    path: String,
    title: Option<String>,
    datum: Option<Datum>,
    layout: Option<TileDirLayout>,
) -> Result<DatasetInfo, AppError> {
    let info =
        import_directory_dataset(&state.catalog, PathBuf::from(path), title, datum, layout).await?;
    state.readers.invalidate(&info.id);
    Ok(info)
}

/// 零拷贝纳管已有 Cesium Quantized-Mesh 1.0 地形目录（含 `layer.json`）。
#[tauri::command]
#[specta::specta]
pub async fn dataset_import_terrain(
    state: State<'_, AppState>,
    path: String,
    title: Option<String>,
) -> Result<DatasetInfo, AppError> {
    import_terrain_dataset(&state.catalog, PathBuf::from(path), title).await
}

/// 删除数据集（`delete_files` 默认为 `true`；传 `false` 仅移除目录记录而不删除磁盘文件）。
#[tauri::command]
#[specta::specta]
pub async fn dataset_delete(
    state: State<'_, AppState>,
    id: String,
    delete_files: Option<bool>,
) -> Result<(), AppError> {
    // 先释放 MBTiles 连接池句柄，避免 Windows 上因文件占用导致删除失败
    state.readers.invalidate(&id);
    delete_dataset_with_options(&state.catalog, &id, delete_files.unwrap_or(true)).await
}
