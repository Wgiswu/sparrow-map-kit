import { callCmd } from './invoke'
import type {
  AreaSpec,
  DatasetInfo,
  DatasetKind,
  DatasetZoomInfo,
  Datum,
  DirPreviewResult,
  EstimateResult,
  ExportCheck,
  MosaicExportSpec,
  RegionItem,
  ServerStatus,
  TaskDetail,
  TaskKind,
  TaskSummary,
  TerrainExportCheck,
  TerrainExportSpec,
  TileDirLayout,
  TileTaskSpec,
  ValidateReport,
} from './types'

export const importArea = (path: string) => callCmd<AreaSpec[]>('area_import', { path })
export const validateArea = (area: AreaSpec) => callCmd<ValidateReport>('area_validate', { area })
export const getRegionChildren = (adcode: string) =>
  callCmd<RegionItem[]>('region_children', { adcode })
export const getRegionBoundary = (adcode: string, bboxOnly: boolean) =>
  callCmd<AreaSpec>('region_boundary', { adcode, bboxOnly })

export const estimateCover = (
  sourceId: string,
  area: AreaSpec,
  zooms: number[],
  sample: boolean,
) => callCmd<EstimateResult>('cover_estimate', { sourceId, area, zooms, sample })

export const createTileTask = (spec: TileTaskSpec, start: boolean) =>
  callCmd<TaskSummary>('task_create_tiles', { spec, start })
export const startTask = (id: string) => callCmd<TaskSummary>('task_start', { id })
export const pauseTask = (id: string) => callCmd<TaskSummary>('task_pause', { id })
export const resumeTask = (id: string) => callCmd<TaskSummary>('task_resume', { id })
export const cancelTask = (id: string) => callCmd<TaskSummary>('task_cancel', { id })
export const deleteTask = (id: string, deleteData: boolean) =>
  callCmd<void>('task_delete', { id, deleteData })
export const listTasks = (kind?: TaskKind) => callCmd<TaskSummary[]>('task_list', { kind })
export const getTaskDetail = (id: string) => callCmd<TaskDetail>('task_detail', { id })
export const retryFailedTask = (id: string) => callCmd<TaskSummary>('task_retry_failed', { id })

export const listDatasets = (kind?: DatasetKind) =>
  callCmd<DatasetInfo[]>('dataset_list', { kind })
export const getDatasetInfo = (id: string) => callCmd<DatasetInfo>('dataset_info', { id })
export const getDatasetTileZooms = (id: string) =>
  callCmd<DatasetZoomInfo>('dataset_tile_zooms', { id })
export const importMbtilesDataset = (
  path: string,
  title?: string | null,
  datum?: Datum | null,
) => callCmd<DatasetInfo>('dataset_import_mbtiles', { path, title: title ?? null, datum: datum ?? null })
export const previewDirectoryDataset = (path: string, layout?: TileDirLayout | null) =>
  callCmd<DirPreviewResult>('dataset_preview_dir', { path, layout: layout ?? null })
export const importDirectoryDataset = (
  path: string,
  title?: string | null,
  datum?: Datum | null,
  layout?: TileDirLayout | null,
) =>
  callCmd<DatasetInfo>('dataset_import_dir', {
    path,
    title: title ?? null,
    datum: datum ?? null,
    layout: layout ?? null,
  })
export const importTerrainDataset = (path: string, title?: string | null) =>
  callCmd<DatasetInfo>('dataset_import_terrain', { path, title: title ?? null })
export const deleteDataset = (id: string, deleteFiles = true) =>
  callCmd<void>('dataset_delete', { id, deleteFiles })

export const startTileServer = (port?: number | null, lan?: boolean | null) =>
  callCmd<ServerStatus>('server_start', { port: port ?? null, lan: lan ?? null })
export const stopTileServer = () => callCmd<ServerStatus>('server_stop')
export const getTileServerStatus = () => callCmd<ServerStatus>('server_status')

export const checkMosaicExport = (spec: MosaicExportSpec) =>
  callCmd<ExportCheck>('export_mosaic_check', { spec })
export const createMosaicExport = (spec: MosaicExportSpec, startNow = true) =>
  callCmd<TaskSummary>('export_mosaic_create', { spec, startNow })

export const checkTerrainExport = (spec: TerrainExportSpec) =>
  callCmd<TerrainExportCheck>('export_terrain_check', { spec })
export const createTerrainExport = (spec: TerrainExportSpec, startNow = true) =>
  callCmd<TaskSummary>('export_terrain_create', { spec, startNow })
