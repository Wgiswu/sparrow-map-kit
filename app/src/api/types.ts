export type Datum = 'WGS84' | 'GCJ02' | 'BD09' | 'CGCS2000'
export type TaskKind = 'tiles' | 'export' | 'weather'
export type DatasetKind = 'tiles' | 'terrain' | 'grid'
export type TaskState =
  | 'created'
  | 'queued'
  | 'running'
  | 'pausing'
  | 'paused'
  | 'completed'
  | 'completedWithErrors'
  | 'failed'
  | 'canceled'

export type LogLevel = 'debug' | 'info' | 'warn' | 'error'
export type ProxyMode = 'none' | 'system' | 'http' | 'socks5'
export type ThemeMode = 'system' | 'light' | 'dark'
export type TmsId = 'WebMercatorQuad' | 'WorldCrs84Quad' | 'BaiduMercator'

export interface AppError {
  code: string
  message: string
  detail: string | null
}

export interface MultiPolygonDto {
  polygons: [number, number][][][]
}

export interface AreaSpec {
  geometry: MultiPolygonDto
  datum: Datum
  bufferTiles: number
  label: string | null
}

export interface ValidateReport {
  ok: boolean
  vertexCount: number
  bboxWgs84: [number, number, number, number]
  warnings: string[]
}

export interface RegionItem {
  adcode: string
  name: string
  level: string
  center: [number, number]
  bbox: [number, number, number, number]
  childrenNum: number
  parentAdcode: string | null
}

export interface Settings {
  net: {
    proxy: {
      mode: ProxyMode
      url: string
    }
    userAgent: string
    connectTimeoutMs: number
    requestTimeoutMs: number
  }
  download: {
    globalConcurrency: number
    perHostConcurrency: number
    retries: number
    failureRounds: number
    maxRunningTasks: number
  }
  export: {
    memoryBudgetMb: number
  }
  preview: {
    cacheMb: number
  }
  server: {
    port: number
    autoStart: boolean
    lan: boolean
  }
  ui: {
    theme: ThemeMode
    closeToTray: boolean
    floatingWindow: boolean
    trayHintShown: boolean
    autoCheckUpdate: boolean
  }
  log: {
    level: 'debug' | 'info' | 'warn'
  }
}

export interface AppInfo {
  name: string
  version: string
  buildDate: string
  tauriVersion: string
  webviewVersion: string
  workspaceDir: string
  logDir: string
}

export interface SystemStats {
  cpuPercent: number
  memRssBytes: number
  netRxBps: number
  netTxBps: number
}

export interface UpdateCheckResult {
  available: boolean
  currentVersion: string
  version: string | null
  notes: string | null
  pubDate: string | null
  downloadUrl: string | null
}

export interface UpdateProgressPayload {
  stage: 'downloading' | 'verifying' | 'installing' | string
  downloadedBytes: number
  totalBytes: number | null
}

export interface SourceInfo {
  id: string
  name: string
  group: string
  kind: 'xyz' | 'wms'
  datum: Datum
  tms: TmsId
  zoom: [number, number]
  tileSize: number
  format: 'png' | 'jpeg' | 'webp' | 'auto'
  attribution: string
  notice: string
  limits: {
    concurrency: number
    qps: number
  }
  builtin: boolean
  enabled: boolean
  favorite: boolean
  overridden: boolean
  needsCredential: boolean
  credentialName: string | null
  hasCredential: boolean
}

export interface SourceTestResult {
  status: number
  millis: number
  bytes: number
  format: string | null
  contentType: string | null
  url: string
}

export type TileStorageMode = 'mbtiles' | 'directory'
export type TileOutputFormat = 'original' | 'png' | 'jpeg' | 'webp'

export interface DownloadOptions {
  concurrency: number | null
  qps: number | null
  retries: number
  failureRounds: number
  adaptive: boolean
  storage: TileStorageMode
  outputDir: string | null
  outputFormat: TileOutputFormat
  jpegQuality: number
}

export interface TileTaskSpec {
  version: number
  name: string
  sourceId: string
  area: AreaSpec
  zooms: number[]
  options: DownloadOptions
}

export interface ZoomEstimate {
  z: number
  tiles: number
  sampled: number
  sampleOk: number
  avgBytes: number | null
  emptyRatio: number | null
}

export interface EstimateResult {
  perZoom: ZoomEstimate[]
  totalTiles: number
  estBytes: number | null
  estSecs: number | null
  coverMs: number
  warnings: string[]
}

export interface TaskSummary {
  id: string
  kind: TaskKind
  name: string
  state: TaskState
  total: number
  done: number
  empty: number
  failed: number
  bytes: number
  createdAt: number
  updatedAt: number
  datasetId: string | null
}

export interface TaskProgress {
  taskId: string
  phase: string
  total: number
  done: number
  empty: number
  failed: number
  bytes: number
  tps: number
  bps: number
  etaSecs: number | null
  concurrency: number
  currentZoom: number | null
}

export interface TaskStateChanged {
  taskId: string
  state: TaskState
  reason: string | null
}

export interface TaskLog {
  taskId: string
  ts: number
  level: LogLevel
  msg: string
}

export interface ZoomProgress {
  z: number
  total: number
  done: number
}

export interface FailedTile {
  z: number
  x: number
  y: number
  attempts: number
  lastError: string
}

export interface TaskDetail {
  summary: TaskSummary
  specJson: string
  perZoom: ZoomProgress[]
  recentLogs: TaskLog[]
  failedSample: FailedTile[]
}

export type TileDirLayout = 'zxy' | 'zyx' | 'zxyTms' | 'zyxTms' | 'arcGisExploded'

export interface DirPreviewResult {
  layout: TileDirLayout
  detectionNote: string
  minZoom: number | null
  maxZoom: number | null
  sampleTileCount: number
  bounds: [number, number, number, number] | null
  format: string | null
  datum: Datum | null
  suggestedTitle: string | null
  warning: string | null
}

export interface DatasetInfo {
  id: string
  kind: DatasetKind
  title: string
  path: string
  exists?: boolean
  bytes: number
  minZoom: number | null
  maxZoom: number | null
  bounds: [number, number, number, number] | null
  format: string | null
  sourceId: string | null
  datum: Datum | null
  tileLayout?: TileDirLayout | null
  attribution: string | null
  createdAt: number
}

export interface CredentialStatus {
  name: string
  isSet: boolean
}

export interface ProxyTestResult {
  ok: boolean
  millis: number
  error: string | null
}

export interface ServerStatus {
  running: boolean
  port: number
  lan: boolean
  localUrl: string
  lanUrls: string[]
}

export interface DatasetZoomInfo {
  zooms: number[]
  hasEmbeddedArea: boolean
}

export type DemEncoding = 'terrarium' | 'mapboxRgb'
export type MosaicFormat = 'cog' | 'geoTiff' | 'png' | 'jpeg' | 'demCog' | 'demGeoTiff'
export type GcjCorrection = 'perTileShift' | 'perPixel'

export interface MosaicExportSpec {
  datasetId: string
  zoom: number
  format: MosaicFormat
  jpegQuality?: number
  demEncoding?: DemEncoding | null
  clipToArea?: boolean
  clipArea?: AreaSpec | null
  background?: [number, number, number, number] | null
  correctGcj?: GcjCorrection | null
  outputPath: string
}

export interface ExportCheck {
  widthPx: number
  heightPx: number
  tileCols: number
  tileRows: number
  totalTiles: number
  estOutputBytes: number
  estMemoryBytes: number
  warnings: string[]
  availableZooms: number[]
  hasEmbeddedArea: boolean
}

export interface TerrainExportSpec {
  datasetId: string
  maxZoom: number
  demEncoding: DemEncoding
  maxErrorM: number
  includeNormals: boolean
  outputDir: string
  title?: string | null
  registerDataset: boolean
}

export interface TerrainExportCheck {
  minZoom: number
  maxZoom: number
  totalTiles: number
  estOutputBytes: number
  bounds: [number, number, number, number]
  availableSourceZooms: number[]
  warnings: string[]
}
