<script setup lang="ts">
import { computed, h, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import {
  NAlert,
  NButton,
  NCheckbox,
  NDataTable,
  NDropdown,
  NEmpty,
  NInput,
  NInputNumber,
  NModal,
  NPopover,
  NSelect,
  NSlider,
  NSpace,
  NSwitch,
  NTag,
  NText,
  NTooltip,
  type DataTableColumns,
  type DropdownOption,
} from 'naive-ui'
import { open as openDialog } from '@tauri-apps/plugin-dialog'
import { openUrl } from '@tauri-apps/plugin-opener'
import maplibregl from 'maplibre-gl'
import 'maplibre-gl/dist/maplibre-gl.css'
import { useSettingsStore } from '@/stores/settings'
import { useSourcesStore } from '@/stores/sources'
import { isTauriRuntime } from '@/api/invoke'
import {
  deleteDataset,
  getTileServerStatus,
  importDirectoryDataset,
  importMbtilesDataset,
  importTerrainDataset,
  listDatasets,
  previewDirectoryDataset,
  startTileServer,
  stopTileServer,
} from '@/api/tasks'
import { openPath } from '@/api/system'
import { notifyError, notifySuccess } from '@/api/error'
import type {
  DatasetInfo,
  Datum,
  DirPreviewResult,
  ServerStatus,
  TileDirLayout,
} from '@/api/types'
import { expandBoundsForDatum } from '@/utils/area'
import { formatBytes } from '@/utils/format'
import { isTransparentOverlaySource } from '@/utils/layers'
import { smkUrl } from '@/utils/smkUrl'
import SmkIcon from '@/components/common/SmkIcon.vue'
import ExportMosaicModal from '@/components/datasets/ExportMosaicModal.vue'
import CesiumTerrainPreview from '@/components/datasets/CesiumTerrainPreview.vue'

interface DatasetPreviewLayer {
  datasetId: string
  opacity: number
  visible: boolean
}

const settingsStore = useSettingsStore()
const sourcesStore = useSourcesStore()

const datasets = ref<DatasetInfo[]>([])
const loading = ref(false)
const searchText = ref('')
const kindFilter = ref<'all' | 'tiles' | 'terrain'>('all')
/** 叠加预览栈：第 0 项位于最顶层 */
const previewLayers = ref<DatasetPreviewLayer[]>([])
/** 当前正在 3D 预览的 Cesium 地形数据集（非空时右侧切为 CesiumJS 3D 视口） */
const activeTerrainPreview = ref<DatasetInfo | null>(null)
const compareLive = ref(false)
const compareSourceId = ref<string | null>(null)
const compareLiveOpacity = ref(0.85)
const currentZoom = ref(10)

// 本地 HTTP 瓦片服务状态
const serverStatus = ref<ServerStatus>({
  running: false,
  port: 0,
  lan: false,
  localUrl: '',
  lanUrls: [],
})
const serverBusy = ref(false)
const serverPortInput = ref(0)
const serverLanInput = ref(false)
const serverAutoStartInput = ref(false)

// 外部瓦片/地形纳管导入弹窗
const importModalOpen = ref(false)
const importKind = ref<'dir' | 'mbtiles' | 'terrain'>('dir')
const importPath = ref('')
const importTitle = ref('')
const importDatum = ref<Datum>('WGS84')
const importLayout = ref<'auto' | TileDirLayout>('auto')
const importPreview = ref<DirPreviewResult | null>(null)
const importPreviewLoading = ref(false)
const importPreviewError = ref<string | null>(null)
const importing = ref(false)

const tileLayoutOptions: Array<{ label: string; value: 'auto' | TileDirLayout }> = [
  { label: '自动识别（推荐：兼容 ZXY / ZYX / TMS / ArcGIS）', value: 'auto' },
  { label: '标准 XYZ：{z}/{x}/{y}.{ext}（OSM / 谷歌 / 高德等）', value: 'zxy' },
  { label: '行列互换 ZYX：{z}/{y}/{x}.{ext}（天地图 / 部分下载器）', value: 'zyx' },
  { label: 'TMS 反向 XYZ：{z}/{x}/{y_tms}.{ext}（gdal2tiles 等）', value: 'zxyTms' },
  { label: 'TMS 反向 ZYX：{z}/{y_tms}/{x}.{ext}', value: 'zyxTms' },
  { label: 'ArcGIS 散列缓存：L{zz}/R{hex}/C{hex}.{ext}', value: 'arcGisExploded' },
]

function formatTileLayoutShort(layout?: TileDirLayout | null): string {
  switch (layout) {
    case 'zyx':
      return 'ZYX {z}/{y}/{x}'
    case 'zxyTms':
      return 'TMS {z}/{x}/{y}'
    case 'zyxTms':
      return 'TMS {z}/{y}/{x}'
    case 'arcGisExploded':
      return 'ArcGIS L/R/C'
    default:
      return 'ZXY {z}/{x}/{y}'
  }
}

async function refreshImportDirPreview(
  path: string,
  selectedLayout: 'auto' | TileDirLayout,
  applyDetectedDefaults = false,
): Promise<void> {
  if (!path || !isTauriRuntime()) return
  importPreviewLoading.value = true
  importPreviewError.value = null
  try {
    const res = await previewDirectoryDataset(
      path,
      selectedLayout === 'auto' ? null : selectedLayout,
    )
    importPreview.value = res
    if (applyDetectedDefaults) {
      if (res.suggestedTitle) importTitle.value = res.suggestedTitle
      if (res.datum) importDatum.value = res.datum
    }
  } catch (e) {
    importPreview.value = null
    importPreviewError.value = e instanceof Error ? e.message : String(e)
  } finally {
    importPreviewLoading.value = false
  }
}

watch(importLayout, (next) => {
  if (importModalOpen.value && importKind.value === 'dir' && importPath.value) {
    void refreshImportDirPreview(importPath.value, next, false)
  }
})

// 大图拼接导出弹窗
const exportModalOpen = ref(false)
const exportTargetDataset = ref<DatasetInfo | null>(null)

// 安全删除确认弹窗（默认不删除磁盘原始文件）
const deleteModalOpen = ref(false)
const deleteTarget = ref<DatasetInfo | null>(null)
const deleteFilesChecked = ref(false)
const deleting = ref(false)

const mapEl = ref<HTMLDivElement | null>(null)
let map: maplibregl.Map | null = null
let mapReady = false

const totalBytes = computed(() => datasets.value.reduce((acc, d) => acc + d.bytes, 0))
const tileOnlyDatasets = computed(() => datasets.value.filter((d) => d.kind === 'tiles'))

const datasetMap = computed(() => {
  const m = new Map<string, DatasetInfo>()
  for (const d of datasets.value) m.set(d.id, d)
  return m
})

const activePreviewItems = computed(() =>
  previewLayers.value
    .map((layer) => ({ layer, dataset: datasetMap.value.get(layer.datasetId) }))
    .filter((x): x is { layer: DatasetPreviewLayer; dataset: DatasetInfo } => Boolean(x.dataset)),
)

const primaryDataset = computed<DatasetInfo | null>(
  () => activePreviewItems.value[0]?.dataset ?? null,
)

const lowestLoadedMinZoom = computed<number>(() => {
  if (activePreviewItems.value.length === 0) return 0
  return Math.min(...activePreviewItems.value.map((x) => x.dataset.minZoom ?? 0))
})

const belowMinZoom = computed(
  () => activePreviewItems.value.length > 0 && currentZoom.value + 0.05 < lowestLoadedMinZoom.value,
)

const effectiveCompareSourceId = computed<string | null>(
  () =>
    compareSourceId.value ??
    primaryDataset.value?.sourceId ??
    sourcesStore.enabledSources[0]?.id ??
    null,
)

const effectiveCompareSource = computed(() =>
  effectiveCompareSourceId.value ? sourcesStore.findById(effectiveCompareSourceId.value) : undefined,
)

/** 若在线参考源是透明注记/边界，自动叠在离线瓦片之上；否则作为参考底图放在下方 */
const compareOnTop = computed(() =>
  effectiveCompareSource.value ? isTransparentOverlaySource(effectiveCompareSource.value) : false,
)

const compareSourceOptions = computed(() =>
  sourcesStore.enabledSources.map((s) => ({
    label: `${s.name} (${s.datum})${isTransparentOverlaySource(s) ? ' · 透明置顶' : ''}`,
    value: s.id,
  })),
)

const filteredDatasets = computed(() => {
  const q = searchText.value.trim().toLowerCase()
  return datasets.value.filter((d) => {
    if (kindFilter.value !== 'all' && d.kind !== kindFilter.value) return false
    if (!q) return true
    return (
      d.title.toLowerCase().includes(q) ||
      (d.sourceId ?? '').toLowerCase().includes(q) ||
      (d.format ?? '').toLowerCase().includes(q)
    )
  })
})

function isMbtilesPath(path: string): boolean {
  return path.toLowerCase().endsWith('.mbtiles')
}

function isLayerLoaded(datasetId: string): boolean {
  return previewLayers.value.some((l) => l.datasetId === datasetId)
}

function datasetExists(ds: DatasetInfo): boolean {
  return ds.exists !== false
}

function basenameOfPath(p: string): string {
  const norm = p.replace(/[\\/]+$/, '')
  const parts = norm.split(/[\\/]/)
  const last = parts[parts.length - 1] ?? ''
  return last.replace(/\.mbtiles$/i, '') || '外部离线数据集'
}

// ── 本地 HTTP 瓦片服务控制 ───────────────────────────────────────

function syncServerInputsFromSettings(): void {
  const srv = settingsStore.settings.server
  serverPortInput.value = srv.port
  serverLanInput.value = srv.lan
  serverAutoStartInput.value = srv.autoStart
}

async function refreshServerStatus(): Promise<void> {
  if (!isTauriRuntime()) return
  try {
    serverStatus.value = await getTileServerStatus()
  } catch {
    // ignore
  }
}

async function toggleServer(nextOn: boolean): Promise<void> {
  if (!isTauriRuntime()) return
  serverBusy.value = true
  try {
    if (nextOn) {
      serverStatus.value = await startTileServer(serverPortInput.value, serverLanInput.value)
      notifySuccess(`本地瓦片服务已启动：${serverStatus.value.localUrl}`)
    } else {
      serverStatus.value = await stopTileServer()
      notifySuccess('本地瓦片服务已停止')
    }
  } catch (e) {
    notifyError(e)
  } finally {
    serverBusy.value = false
  }
}

async function applyServerSettingsAndRestart(): Promise<void> {
  if (!isTauriRuntime()) return
  serverBusy.value = true
  try {
    await settingsStore.patch({
      server: {
        port: serverPortInput.value,
        lan: serverLanInput.value,
        autoStart: serverAutoStartInput.value,
      },
    })
    if (serverStatus.value.running) {
      serverStatus.value = await startTileServer(serverPortInput.value, serverLanInput.value)
      notifySuccess(`本地服务已按新配置重启：${serverStatus.value.localUrl}`)
    } else {
      notifySuccess('服务配置已保存')
    }
  } catch (e) {
    notifyError(e)
  } finally {
    serverBusy.value = false
  }
}

async function openServerIndex(): Promise<void> {
  if (!serverStatus.value.running || !serverStatus.value.localUrl) return
  try {
    await openUrl(serverStatus.value.localUrl)
  } catch (e) {
    notifyError(e)
  }
}

async function copyText(text: string, label: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(text)
    notifySuccess(`已复制${label}`)
  } catch (e) {
    notifyError(e)
  }
}

async function ensureServerRunningForCopy(): Promise<string | null> {
  if (serverStatus.value.running && serverStatus.value.localUrl) {
    return serverStatus.value.localUrl
  }
  if (!isTauriRuntime()) return null
  serverBusy.value = true
  try {
    serverStatus.value = await startTileServer(serverPortInput.value, serverLanInput.value)
    return serverStatus.value.localUrl
  } catch (e) {
    notifyError(e)
    return null
  } finally {
    serverBusy.value = false
  }
}

async function copyServiceUrlForDataset(
  ds: DatasetInfo,
  kind: 'xyz' | 'tilejson' | 'wmts' | 'terrainUrl' | 'terrainCode' | 'terrainLayer',
): Promise<void> {
  const wasRunning = serverStatus.value.running
  const base = await ensureServerRunningForCopy()
  if (!base) return
  const ext = (ds.format ?? 'png').toLowerCase()
  let url = ''
  let label = ''
  if (kind === 'xyz') {
    url = `${base}/tiles/${ds.id}/{z}/{x}/{y}.${ext}`
    label = ' XYZ 瓦片地址（可直接粘贴到 QGIS / MapLibre / Cesium）'
  } else if (kind === 'tilejson') {
    url = `${base}/tiles/${ds.id}/tilejson.json`
    label = ' TileJSON 3.0 地址'
  } else if (kind === 'wmts') {
    url = `${base}/wmts/1.0.0/WMTSCapabilities.xml`
    label = ' OGC WMTS 服务地址'
  } else if (kind === 'terrainUrl') {
    url = `${base}/terrain/${ds.id}/`
    label = ' Cesium 3D 地形服务地址'
  } else if (kind === 'terrainLayer') {
    url = `${base}/terrain/${ds.id}/layer.json`
    label = ' Cesium 地形 layer.json 地址'
  } else {
    url = `viewer.terrainProvider = await Cesium.CesiumTerrainProvider.fromUrl('${base}/terrain/${ds.id}/', { requestVertexNormals: true });`
    label = ' CesiumJS 加载代码片段'
  }
  await copyText(url, wasRunning ? label : `（已自动启动本地服务）${label}`)
}

// ── 外部已有瓦片目录 / MBTiles / Cesium 地形零拷贝纳管 ────────────

const importMenuOptions: DropdownOption[] = [
  { label: '导入散文件目录（ZXY / ZYX / TMS / ArcGIS）', key: 'dir' },
  { label: '导入 MBTiles 单文件 (.mbtiles)', key: 'mbtiles' },
  { type: 'divider', key: 'imp-d1' },
  { label: '导入 Cesium 3D 地形目录 (.terrain)', key: 'terrain' },
]

async function handleImportSelect(key: string): Promise<void> {
  if (!isTauriRuntime()) return
  try {
    if (key === 'dir') {
      const selected = await openDialog({
        title: '选择已有离线瓦片目录（支持 ZXY / ZYX / TMS / ArcGIS 散列缓存）',
        directory: true,
        multiple: false,
      })
      if (typeof selected === 'string' && selected) {
        importKind.value = 'dir'
        importPath.value = selected
        importTitle.value = basenameOfPath(selected)
        importDatum.value = 'WGS84'
        importLayout.value = 'auto'
        importPreview.value = null
        importPreviewError.value = null
        importModalOpen.value = true
        void refreshImportDirPreview(selected, 'auto', true)
      }
    } else if (key === 'mbtiles') {
      const selected = await openDialog({
        title: '选择已有 MBTiles 文件（零拷贝纳管）',
        multiple: false,
        filters: [{ name: 'MBTiles 离线瓦片库', extensions: ['mbtiles'] }],
      })
      if (typeof selected === 'string' && selected) {
        importKind.value = 'mbtiles'
        importPath.value = selected
        importTitle.value = basenameOfPath(selected)
        importDatum.value = 'WGS84'
        importPreview.value = null
        importPreviewError.value = null
        importModalOpen.value = true
      }
    } else if (key === 'terrain') {
      const selected = await openDialog({
        title: '选择已有 Cesium 地形目录（需含 layer.json 与 {z}/{x}/{y}.terrain）',
        directory: true,
        multiple: false,
      })
      if (typeof selected === 'string' && selected) {
        importKind.value = 'terrain'
        importPath.value = selected
        importTitle.value = basenameOfPath(selected)
        importDatum.value = 'WGS84'
        importPreview.value = null
        importPreviewError.value = null
        importModalOpen.value = true
      }
    }
  } catch (e) {
    notifyError(e)
  }
}

async function submitImport(): Promise<void> {
  if (!importPath.value) return
  importing.value = true
  try {
    const title = importTitle.value.trim() || null
    const chosenLayout = importLayout.value === 'auto' ? null : importLayout.value
    const info =
      importKind.value === 'dir'
        ? await importDirectoryDataset(importPath.value, title, importDatum.value, chosenLayout)
        : importKind.value === 'mbtiles'
          ? await importMbtilesDataset(importPath.value, title, importDatum.value)
          : await importTerrainDataset(importPath.value, title)
    importModalOpen.value = false
    notifySuccess(`已纳管数据集：${info.title}（z${info.minZoom ?? 0}–z${info.maxZoom ?? 0}）`)
    await refresh()
    if (info.kind === 'tiles') {
      previewSingleDataset(info)
    } else if (info.kind === 'terrain') {
      void previewTerrainDataset(info)
    } else {
      fitDatasetBounds(info)
    }
  } catch (e) {
    notifyError(e)
  } finally {
    importing.value = false
  }
}

// ── 大图拼接导出 ─────────────────────────────────────────────────

function openExportModal(ds: DatasetInfo): void {
  if (!datasetExists(ds)) {
    notifyError(new Error(`无法导出：磁盘目录或文件已不存在（${ds.path}）`))
    return
  }
  exportTargetDataset.value = ds
  exportModalOpen.value = true
}

async function previewTerrainDataset(ds: DatasetInfo): Promise<void> {
  if (!datasetExists(ds)) {
    notifyError(new Error(`无法预览：磁盘目录已不存在（${ds.path}），可点击「更多 → 删除」清理记录`))
    return
  }
  const base = await ensureServerRunningForCopy()
  if (!base) {
    notifyError(new Error('无法启动本地 HTTP 地形服务，请检查端口设置'))
    return
  }
  activeTerrainPreview.value = ds
}

function closeTerrainPreview(): void {
  activeTerrainPreview.value = null
  setTimeout(() => {
    map?.resize()
  }, 50)
}

// ── 安全删除 ─────────────────────────────────────────────────────

function promptDeleteDataset(ds: DatasetInfo): void {
  deleteTarget.value = ds
  deleteFilesChecked.value = false
  deleteModalOpen.value = true
}

async function confirmDeleteDataset(): Promise<void> {
  const ds = deleteTarget.value
  if (!ds) return
  deleting.value = true
  try {
    const deleteDisk = datasetExists(ds) && deleteFilesChecked.value
    await deleteDataset(ds.id, deleteDisk)
    notifySuccess(deleteDisk ? '已删除数据集及磁盘文件' : '已从列表移除（磁盘原始文件已保留）')
    previewLayers.value = previewLayers.value.filter((l) => l.datasetId !== ds.id)
    if (activeTerrainPreview.value?.id === ds.id) {
      closeTerrainPreview()
    }
    deleteModalOpen.value = false
    deleteTarget.value = null
    await refresh()
  } catch (e) {
    notifyError(e)
  } finally {
    deleting.value = false
  }
}

// ── 预览地图与叠加逻辑 ───────────────────────────────────────────

function fitDatasetBounds(ds: DatasetInfo): void {
  const safeBounds = expandBoundsForDatum(ds.bounds, ds.datum)
  if (!map || !safeBounds) return
  const [w, s, e, n] = safeBounds
  const clampedW = Math.max(-180, w)
  const clampedE = Math.min(180, e)
  const clampedS = Math.max(-85, Math.min(85, s))
  const clampedN = Math.max(-85, Math.min(85, n))
  const minZ = ds.minZoom ?? 0
  const cam = map.cameraForBounds(
    [
      [clampedW, clampedS],
      [clampedE, clampedN],
    ],
    { padding: 36 },
  )
  if (cam && (cam.zoom ?? 0) < minZ) {
    map.easeTo({
      center: cam.center ?? [(clampedW + clampedE) / 2, (clampedS + clampedN) / 2],
      zoom: minZ + 0.15,
      bearing: 0,
      pitch: 0,
      duration: 400,
    })
    return
  }
  map.fitBounds(
    [
      [clampedW, clampedS],
      [clampedE, clampedN],
    ],
    { padding: 36, duration: 400, bearing: 0, pitch: 0 },
  )
}

function zoomToMinVisibleLevel(): void {
  if (!map) return
  map.easeTo({
    zoom: lowestLoadedMinZoom.value + 0.15,
    duration: 320,
  })
}

async function openDatasetDir(ds: DatasetInfo): Promise<void> {
  if (!datasetExists(ds)) {
    notifyError(new Error(`磁盘路径不存在（${ds.path}），可能已被手动删除或移动`))
    return
  }
  try {
    await openPath(ds.path)
  } catch (e) {
    notifyError(e)
  }
}

async function refresh(): Promise<void> {
  if (!isTauriRuntime()) return
  loading.value = true
  try {
    const all = await listDatasets()
    datasets.value = all.filter((d) => d.kind === 'tiles' || d.kind === 'terrain')
    const validTileIds = new Set(
      datasets.value.filter((d) => d.kind === 'tiles').map((d) => d.id),
    )
    previewLayers.value = previewLayers.value.filter((l) => validTileIds.has(l.datasetId))
  } catch (e) {
    notifyError(e)
  } finally {
    loading.value = false
  }
}

function syncPreviewLayers(): void {
  if (!map || !mapReady) return

  type DesiredLayer = {
    key: string
    tiles: string[]
    tileSize: number
    minzoom: number
    maxzoom: number
    bounds?: [number, number, number, number]
    opacity: number
  }

  const desired: DesiredLayer[] = []
  const liveId = compareLive.value ? effectiveCompareSourceId.value : null
  const liveInfo = effectiveCompareSource.value

  const makeLiveLayer = (sid: string, opacity: number): DesiredLayer => ({
    key: `live-ref-${sid}`,
    tiles: [smkUrl(`/live/${sid}/{z}/{x}/{y}`)],
    tileSize: liveInfo?.tileSize ?? 256,
    minzoom: liveInfo?.zoom[0] ?? 0,
    maxzoom: liveInfo?.zoom[1] ?? 22,
    opacity,
  })

  if (liveId && !compareOnTop.value) {
    desired.push(makeLiveLayer(liveId, 1))
  }

  const bottomToTop = [...activePreviewItems.value].reverse()
  for (const { layer, dataset } of bottomToTop) {
    if (!layer.visible) continue
    desired.push({
      key: `ds-${dataset.id}`,
      tiles: [smkUrl(`/tiles/${dataset.id}/{z}/{x}/{y}`)],
      tileSize: 256,
      minzoom: dataset.minZoom ?? 0,
      maxzoom: dataset.maxZoom ?? 22,
      bounds: expandBoundsForDatum(dataset.bounds, dataset.datum),
      opacity: layer.opacity,
    })
  }

  if (liveId && compareOnTop.value) {
    desired.push(makeLiveLayer(liveId, compareLiveOpacity.value))
  }

  const desiredKeys = new Set(desired.map((d) => d.key))
  const style = map.getStyle()
  for (const lyr of style.layers ?? []) {
    if ((lyr.id.startsWith('ds-') || lyr.id.startsWith('live-ref-')) && !desiredKeys.has(lyr.id)) {
      map.removeLayer(lyr.id)
    }
  }
  for (const srcId of Object.keys(style.sources ?? {})) {
    if ((srcId.startsWith('ds-') || srcId.startsWith('live-ref-')) && !desiredKeys.has(srcId)) {
      map.removeSource(srcId)
    }
  }

  for (const item of desired) {
    if (!map.getSource(item.key)) {
      map.addSource(item.key, {
        type: 'raster',
        tiles: item.tiles,
        tileSize: item.tileSize,
        minzoom: item.minzoom,
        maxzoom: item.maxzoom,
        bounds: item.bounds,
      })
    }
    if (!map.getLayer(item.key)) {
      map.addLayer({
        id: item.key,
        type: 'raster',
        source: item.key,
        paint: { 'raster-opacity': item.opacity },
      })
    } else {
      map.setPaintProperty(item.key, 'raster-opacity', item.opacity)
    }
  }

  for (const item of desired) {
    if (map.getLayer(item.key)) {
      map.moveLayer(item.key)
    }
  }
}

function previewSingleDataset(ds: DatasetInfo): void {
  if (!datasetExists(ds)) {
    notifyError(
      new Error(`无法预览：磁盘目录或文件已不存在（${ds.path}），可点击「更多 → 删除」清理此失效记录`),
    )
    return
  }
  if (activeTerrainPreview.value) {
    closeTerrainPreview()
  }
  previewLayers.value = [{ datasetId: ds.id, opacity: 1, visible: true }]
  if (!compareSourceId.value && ds.sourceId) {
    compareSourceId.value = ds.sourceId
  }
  syncPreviewLayers()
  fitDatasetBounds(ds)
}

function toggleOverlayDataset(ds: DatasetInfo): void {
  const exists = isLayerLoaded(ds.id)
  if (exists) {
    previewLayers.value = previewLayers.value.filter((l) => l.datasetId !== ds.id)
  } else {
    if (!datasetExists(ds)) {
      notifyError(
        new Error(`无法叠加：磁盘目录或文件已不存在（${ds.path}），可点击「更多 → 删除」清理此失效记录`),
      )
      return
    }
    const defaultOpacity = previewLayers.value.length > 0 ? 0.75 : 1
    if (activeTerrainPreview.value) {
      closeTerrainPreview()
    }
    previewLayers.value = [
      { datasetId: ds.id, opacity: defaultOpacity, visible: true },
      ...previewLayers.value,
    ]
    if (previewLayers.value.length === 1) {
      fitDatasetBounds(ds)
    }
  }
  syncPreviewLayers()
}

function setLayerOpacity(datasetId: string, opacity: number): void {
  const target = previewLayers.value.find((l) => l.datasetId === datasetId)
  if (target) {
    target.opacity = Math.max(0.05, Math.min(1, opacity))
  }
}

function setLayerVisible(datasetId: string, visible: boolean): void {
  const target = previewLayers.value.find((l) => l.datasetId === datasetId)
  if (target) {
    target.visible = visible
  }
}

function moveLayer(datasetId: string, delta: -1 | 1): void {
  const idx = previewLayers.value.findIndex((l) => l.datasetId === datasetId)
  if (idx < 0) return
  const next = idx + delta
  if (next < 0 || next >= previewLayers.value.length) return
  const copy = [...previewLayers.value]
  const [item] = copy.splice(idx, 1)
  if (!item) return
  copy.splice(next, 0, item)
  previewLayers.value = copy
}

function removeLayer(datasetId: string): void {
  previewLayers.value = previewLayers.value.filter((l) => l.datasetId !== datasetId)
}

function clearPreviewLayers(): void {
  previewLayers.value = []
}

function onToggleCompareLive(enabled: boolean): void {
  compareLive.value = enabled
  if (enabled && !compareOnTop.value) {
    const top = previewLayers.value[0]
    if (top && top.opacity >= 0.99) {
      top.opacity = 0.7
    }
  }
}

function resetPreviewView(): void {
  if (!map) return
  if (primaryDataset.value?.bounds) {
    fitDatasetBounds(primaryDataset.value)
    return
  }
  map.easeTo({ center: [116.4, 39.9], zoom: 10, bearing: 0, pitch: 0, duration: 400 })
}

watch(
  [previewLayers, compareLive, compareSourceId, compareLiveOpacity, datasets],
  () => syncPreviewLayers(),
  { deep: true },
)

watch(
  () => settingsStore.isDark,
  (dark) => {
    if (map && map.getLayer('bg')) {
      map.setPaintProperty('bg', 'background-color', dark ? '#0c0c0e' : '#eceff4')
    }
  },
)

function buildRowMenuOptions(row: DatasetInfo): DropdownOption[] {
  const missing = !datasetExists(row)
  if (row.kind === 'terrain') {
    return [
      { label: '复制 Cesium 地形地址 (/terrain/.../)', key: 'copy-terrain-url', disabled: missing },
      { label: '复制 CesiumJS 加载代码片段', key: 'copy-terrain-code', disabled: missing },
      { label: '复制 layer.json 地址', key: 'copy-terrain-layer', disabled: missing },
      { type: 'divider', key: 'd1' },
      { label: '打开磁盘目录', key: 'open-dir', disabled: missing },
      {
        label: missing ? '清理失效记录…' : '删除地形数据集…',
        key: 'delete',
        props: { style: 'color: var(--smk-crimson)' },
      },
    ]
  }
  return [
    { label: '复制 XYZ 瓦片地址（QGIS / Web）', key: 'copy-xyz', disabled: missing },
    { label: '复制 OGC WMTS 服务地址', key: 'copy-wmts', disabled: missing },
    { label: '复制 TileJSON 3.0 地址', key: 'copy-tilejson', disabled: missing },
    { type: 'divider', key: 'd1' },
    { label: '打开磁盘目录', key: 'open-dir', disabled: missing },
    {
      label: missing ? '清理失效记录…' : '删除数据集…',
      key: 'delete',
      props: { style: 'color: var(--smk-crimson)' },
    },
  ]
}

function handleRowMenuSelect(row: DatasetInfo, key: string): void {
  if (key === 'copy-xyz') void copyServiceUrlForDataset(row, 'xyz')
  else if (key === 'copy-wmts') void copyServiceUrlForDataset(row, 'wmts')
  else if (key === 'copy-tilejson') void copyServiceUrlForDataset(row, 'tilejson')
  else if (key === 'copy-terrain-url') void copyServiceUrlForDataset(row, 'terrainUrl')
  else if (key === 'copy-terrain-code') void copyServiceUrlForDataset(row, 'terrainCode')
  else if (key === 'copy-terrain-layer') void copyServiceUrlForDataset(row, 'terrainLayer')
  else if (key === 'open-dir') void openDatasetDir(row)
  else if (key === 'delete') promptDeleteDataset(row)
}

function formatBoundsText(bounds: [number, number, number, number] | null): string {
  if (!bounds) return '--'
  return `${bounds[0].toFixed(4)}° ~ ${bounds[2].toFixed(4)}°E, ${bounds[1].toFixed(4)}° ~ ${bounds[3].toFixed(4)}°N`
}

function renderDatasetDetailPopover(row: DatasetInfo) {
  const missing = !datasetExists(row)
  const storageLabel =
    row.kind === 'terrain'
      ? 'Cesium 3D 地形 (.terrain)'
      : isMbtilesPath(row.path)
        ? 'MBTiles 单文件'
        : `散文件目录 · ${formatTileLayoutShort(row.tileLayout)}`
  const fmtLabel =
    row.kind === 'terrain' ? 'Quantized-Mesh 1.0' : (row.format ?? 'png').toUpperCase()
  const metaRows: Array<{ label: string; value: string; mono?: boolean }> = [
    { label: '级别范围', value: `z${row.minZoom ?? 0} – z${row.maxZoom ?? 0}`, mono: true },
    { label: '占用空间', value: formatBytes(row.bytes), mono: true },
    { label: '地理范围', value: formatBoundsText(row.bounds), mono: true },
  ]
  if (row.sourceId) {
    metaRows.push({ label: '图源标识', value: row.sourceId, mono: true })
  }
  return h('div', { style: 'display: flex; flex-direction: column' }, [
    h(
      'div',
      {
        style:
          'font-size: 13px; font-weight: 700; color: var(--smk-text); line-height: 1.4; word-break: break-word; margin-bottom: 6px',
      },
      row.title,
    ),
    h(NSpace, { size: 5, wrap: true, style: 'margin-bottom: 8px' }, () => [
      h(
        NTag,
        { size: 'tiny', bordered: false, type: row.kind === 'terrain' ? 'info' : 'primary' },
        { default: () => storageLabel },
      ),
      h(NTag, { size: 'tiny', bordered: false, class: 'smk-mono' }, { default: () => fmtLabel }),
      row.datum
        ? h(
            NTag,
            {
              size: 'tiny',
              bordered: false,
              type: row.datum === 'GCJ02' ? 'warning' : 'success',
              class: 'smk-mono',
            },
            { default: () => row.datum },
          )
        : null,
      missing
        ? h(NTag, { size: 'tiny', bordered: false, type: 'error' }, { default: () => '磁盘文件缺失' })
        : null,
    ]),
    h(
      'div',
      { style: 'display: flex; flex-direction: column; gap: 4px; margin-bottom: 8px' },
      metaRows.map((m) =>
        h(
          'div',
          { style: 'display: flex; align-items: baseline; gap: 10px; font-size: 11.5px; line-height: 1.4' },
          [
            h('span', { style: 'width: 54px; flex-shrink: 0; color: var(--smk-text-3)' }, m.label),
            h(
              'span',
              {
                class: m.mono ? 'smk-mono' : undefined,
                style: 'color: var(--smk-text-2); word-break: break-all',
              },
              m.value,
            ),
          ],
        ),
      ),
    ),
    h(
      'div',
      {
        class: 'smk-mono',
        style:
          'font-size: 11px; line-height: 1.45; color: var(--smk-text-3); background: var(--smk-surface-2); border: 1px solid var(--smk-border); border-radius: 6px; padding: 5px 8px; word-break: break-all',
      },
      row.path,
    ),
  ])
}

const columns = computed<DataTableColumns<DatasetInfo>>(() => [
  {
    title: '数据集名称',
    key: 'title',
    render: (row) => {
      const loaded = isLayerLoaded(row.id) || activeTerrainPreview.value?.id === row.id
      const missing = !datasetExists(row)
      return h(
        NPopover,
        {
          trigger: 'hover',
          placement: 'right-start',
          delay: 180,
          duration: 120,
          style: { maxWidth: '380px', padding: '10px 12px' },
        },
        {
          trigger: () =>
            h(
              'div',
              {
                class: 'smk-ds-name-cell',
              },
              [
                h(
                  'span',
                  {
                    class: 'smk-ds-name-text',
                    style: {
                      fontWeight: loaded ? '600' : '500',
                      color: missing
                        ? 'var(--smk-text-3)'
                        : loaded
                          ? 'var(--smk-accent)'
                          : 'var(--smk-text)',
                      textDecoration: missing ? 'line-through' : 'none',
                    },
                  },
                  row.title,
                ),
                missing
                  ? h(
                      NTag,
                      {
                        size: 'tiny',
                        bordered: false,
                        type: 'error',
                        class: 'smk-nowrap',
                        style: 'flex-shrink: 0',
                      },
                      { default: () => '缺失' },
                    )
                  : row.datum === 'GCJ02'
                    ? h(
                        NTag,
                        {
                          size: 'tiny',
                          bordered: false,
                          type: 'warning',
                          class: 'smk-nowrap',
                          style: 'flex-shrink: 0',
                        },
                        { default: () => 'GCJ02' },
                      )
                    : null,
              ],
            ),
          default: () => renderDatasetDetailPopover(row),
        },
      )
    },
  },
  {
    title: '级别',
    key: 'zooms',
    width: 58,
    render: (row) => h('span', { class: 'smk-mono smk-nowrap' }, `z${row.minZoom ?? 0}-${row.maxZoom ?? 0}`),
  },
  {
    title: '大小',
    key: 'bytes',
    width: 70,
    render: (row) => h('span', { class: 'smk-mono smk-nowrap' }, formatBytes(row.bytes)),
  },
  {
    title: '格式',
    key: 'format',
    width: 104,
    render: (row) => {
      if (row.kind === 'terrain') {
        return h(
          NTag,
          { size: 'tiny', bordered: false, type: 'info', class: 'smk-nowrap' },
          { default: () => '3D 地形' },
        )
      }
      const isMbtiles = isMbtilesPath(row.path)
      return h(NSpace, { size: 4, wrap: false, align: 'center' }, () => [
        h(
          NTag,
          { size: 'tiny', bordered: false, type: isMbtiles ? 'default' : 'primary', class: 'smk-nowrap' },
          { default: () => (isMbtiles ? 'MBTiles' : '目录') },
        ),
        h(
          NTag,
          { size: 'tiny', bordered: false, class: 'smk-mono smk-nowrap' },
          { default: () => (row.format ?? 'png').toUpperCase() },
        ),
      ])
    },
  },
  {
    title: '操作',
    key: 'actions',
    width: 224,
    render: (row) => {
      const missing = !datasetExists(row)
      if (row.kind === 'terrain') {
        const isViewing3d = activeTerrainPreview.value?.id === row.id
        return h(NSpace, { size: 5, wrap: false, align: 'center' }, () => [
          h(
            NButton,
            {
              size: 'tiny',
              type: isViewing3d ? 'success' : 'info',
              secondary: !isViewing3d,
              disabled: missing,
              class: 'smk-nowrap',
              onClick: () => void previewTerrainDataset(row),
            },
            { default: () => '3D 预览' },
          ),
          h(
            NButton,
            {
              size: 'tiny',
              secondary: true,
              disabled: missing,
              class: 'smk-nowrap',
              onClick: () => void copyServiceUrlForDataset(row, 'terrainUrl'),
            },
            { default: () => '复制地址' },
          ),
          h(
            NDropdown,
            {
              trigger: 'click',
              placement: 'bottom-end',
              options: buildRowMenuOptions(row),
              onSelect: (key: string) => handleRowMenuSelect(row, key),
            },
            {
              default: () =>
                h(
                  NButton,
                  { size: 'tiny', quaternary: true, class: 'smk-nowrap' },
                  { default: () => '更多' },
                ),
            },
          ),
        ])
      }
      const loaded = isLayerLoaded(row.id)
      const isPrimary = primaryDataset.value?.id === row.id
      return h(NSpace, { size: 5, wrap: false, align: 'center' }, () => [
        h(
          NButton,
          {
            size: 'tiny',
            type: isPrimary ? 'success' : 'primary',
            secondary: !isPrimary,
            disabled: missing,
            class: 'smk-nowrap',
            onClick: () => previewSingleDataset(row),
          },
          { default: () => '预览' },
        ),
        h(
          NButton,
          {
            size: 'tiny',
            type: loaded ? 'warning' : 'default',
            secondary: true,
            disabled: missing && !loaded,
            class: 'smk-nowrap',
            onClick: () => toggleOverlayDataset(row),
          },
          { default: () => (loaded ? '移除' : '+叠加') },
        ),
        h(
          NButton,
          {
            size: 'tiny',
            secondary: true,
            disabled: missing,
            class: 'smk-nowrap',
            onClick: () => openExportModal(row),
          },
          { default: () => '导出' },
        ),
        h(
          NDropdown,
          {
            trigger: 'click',
            placement: 'bottom-end',
            options: buildRowMenuOptions(row),
            onSelect: (key: string) => handleRowMenuSelect(row, key),
          },
          {
            default: () =>
              h(
                NButton,
                { size: 'tiny', quaternary: true, class: 'smk-nowrap' },
                { default: () => '更多' },
              ),
          },
        ),
      ])
    },
  },
])

onMounted(() => {
  syncServerInputsFromSettings()
  void refresh()
  void refreshServerStatus()
  if (mapEl.value) {
    map = new maplibregl.Map({
      container: mapEl.value,
      renderWorldCopies: false,
      style: {
        version: 8,
        sources: {},
        layers: [
          {
            id: 'bg',
            type: 'background',
            paint: { 'background-color': settingsStore.isDark ? '#0e1014' : '#eceff4' },
          },
        ],
      },
      center: [116.4, 39.9],
      zoom: 10,
    })
    map.on('zoomend', () => {
      if (map) currentZoom.value = map.getZoom()
    })
    map.on('moveend', () => {
      if (map) currentZoom.value = map.getZoom()
    })
    map.on('load', () => {
      mapReady = true
      if (map) currentZoom.value = map.getZoom()
      syncPreviewLayers()
    })
  }
})

onBeforeUnmount(() => {
  mapReady = false
  map?.remove()
  map = null
})
</script>

<template>
  <div class="smk-page" style="height: 100%; display: flex; flex-direction: column; overflow: hidden">
    <div class="smk-page-header" style="margin-bottom: 14px; flex-shrink: 0; gap: 12px; flex-wrap: wrap">
      <div>
        <h1 class="smk-page-title">离线数据集（MBTiles / 散文件目录）</h1>
        <div class="smk-page-sub smk-mono">
          共 {{ datasets.length }} 个瓦片库 · 累计占用 {{ formatBytes(totalBytes) }} · 支持同屏叠加、HTTP/WMTS 发布与大图拼接导出
        </div>
      </div>

      <div style="display: flex; align-items: center; gap: 8px; flex-wrap: wrap">
        <!-- 本地 HTTP 瓦片服务（XYZ / TileJSON / OGC WMTS）紧凑控制条 -->
        <div class="smk-srv-pill" :class="{ 'is-on': serverStatus.running }">
          <span class="smk-srv-dot" :class="{ 'is-on': serverStatus.running }" />
          <span style="font-size: 12px; font-weight: 600; color: var(--smk-text)" class="smk-nowrap">
            本地服务
          </span>
          <NSwitch
            :value="serverStatus.running"
            :loading="serverBusy"
            size="small"
            @update:value="toggleServer"
          />

          <template v-if="serverStatus.running">
            <button
              type="button"
              class="smk-srv-url smk-mono"
              :title="`点击在浏览器打开服务索引页：${serverStatus.localUrl}`"
              @click="openServerIndex"
            >
              {{ serverStatus.localUrl.replace(/^http:\/\//, '') }}
              <SmkIcon name="external-link" :size="11" />
            </button>
            <NTag v-if="serverStatus.lan" size="tiny" :bordered="false" type="warning" class="smk-nowrap">
              LAN
            </NTag>
          </template>

          <NPopover trigger="click" placement="bottom-end" :width="320">
            <template #trigger>
              <button
                type="button"
                class="smk-ds-mini-btn"
                title="本地 HTTP 瓦片服务端口与局域网设置"
                aria-label="本地服务配置"
              >
                <SmkIcon name="sliders" :size="13" />
              </button>
            </template>

            <div style="display: flex; flex-direction: column; gap: 10px">
              <div style="display: flex; align-items: center; justify-content: space-between">
                <span style="font-size: 13px; font-weight: 700; color: var(--smk-text)">
                  本地 HTTP 瓦片服务
                </span>
                <NTag
                  size="tiny"
                  :bordered="false"
                  :type="serverStatus.running ? 'success' : 'default'"
                >
                  {{ serverStatus.running ? `运行中 :${serverStatus.port}` : '已停止' }}
                </NTag>
              </div>
              <div style="font-size: 11.5px; color: var(--smk-text-3); line-height: 1.45">
                只读发布所有离线数据集为标准 XYZ、TileJSON 3.0 与 OGC WMTS 服务，供 QGIS / ArcGIS / MapLibre / Cesium 直接加载。
              </div>

              <div style="display: flex; align-items: center; justify-content: space-between; gap: 10px">
                <span style="font-size: 12px; color: var(--smk-text-2)">监听端口（0=自动）</span>
                <NInputNumber
                  v-model:value="serverPortInput"
                  size="tiny"
                  :min="0"
                  :max="65535"
                  style="width: 116px"
                />
              </div>
              <div style="display: flex; align-items: center; justify-content: space-between; gap: 10px">
                <span style="font-size: 12px; color: var(--smk-text-2)">允许局域网设备访问</span>
                <NSwitch v-model:value="serverLanInput" size="small" />
              </div>
              <div style="display: flex; align-items: center; justify-content: space-between; gap: 10px">
                <span style="font-size: 12px; color: var(--smk-text-2)">随应用自动启动</span>
                <NSwitch v-model:value="serverAutoStartInput" size="small" />
              </div>

              <NAlert v-if="serverLanInput" type="warning" :bordered="false" size="small">
                局域网模式将监听 0.0.0.0（只读无鉴权），同一局域网设备可直接访问你的离线瓦片。
              </NAlert>

              <template v-if="serverStatus.running">
                <div class="smk-srv-links">
                  <div class="smk-srv-link-row">
                    <span class="smk-mono" style="font-size: 11px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap">
                      {{ serverStatus.localUrl }}/wmts/1.0.0/WMTSCapabilities.xml
                    </span>
                    <NButton
                      size="tiny"
                      quaternary
                      type="primary"
                      @click="copyText(`${serverStatus.localUrl}/wmts/1.0.0/WMTSCapabilities.xml`, ' WMTS 地址')"
                    >
                      复制 WMTS
                    </NButton>
                  </div>
                  <div
                    v-for="lanUrl in serverStatus.lanUrls"
                    :key="lanUrl"
                    class="smk-srv-link-row"
                  >
                    <span class="smk-mono" style="font-size: 11px; color: var(--smk-accent)">
                      {{ lanUrl }}
                    </span>
                    <NButton size="tiny" quaternary @click="copyText(lanUrl, '局域网地址')">
                      复制
                    </NButton>
                  </div>
                </div>
              </template>

              <div style="display: flex; justify-content: flex-end; gap: 8px; padding-top: 2px">
                <NButton
                  v-if="serverStatus.running"
                  size="tiny"
                  secondary
                  @click="openServerIndex"
                >
                  打开索引页
                </NButton>
                <NButton
                  size="tiny"
                  type="primary"
                  :loading="serverBusy"
                  @click="applyServerSettingsAndRestart"
                >
                  {{ serverStatus.running ? '保存并重启服务' : '保存配置' }}
                </NButton>
              </div>
            </div>
          </NPopover>
        </div>

        <!-- 零拷贝纳管已有目录/MBTiles/Cesium 地形 -->
        <NDropdown trigger="click" :options="importMenuOptions" @select="handleImportSelect">
          <NButton size="small" type="primary" secondary>
            <template #icon><SmkIcon name="upload" :size="14" /></template>
            导入本地数据
          </NButton>
        </NDropdown>

        <NButton size="small" secondary :loading="loading" @click="refresh">
          <template #icon><SmkIcon name="refresh" :size="14" /></template>
          刷新
        </NButton>
      </div>
    </div>

    <!-- 左右分栏（左侧紧凑表格自动省略超长名称，右侧保留更大 2D/3D 地图视口） -->
    <div
      style="
        flex: 1;
        min-height: 0;
        display: grid;
        grid-template-columns: minmax(560px, 0.84fr) minmax(0, 1.16fr);
        gap: 16px;
      "
    >
      <!-- 左侧数据集列表 -->
      <div
        class="smk-surface-card"
        style="display: flex; flex-direction: column; min-height: 0; overflow: hidden"
      >
        <div
          style="
            margin-bottom: 10px;
            flex-shrink: 0;
            display: flex;
            align-items: center;
            justify-content: space-between;
            gap: 8px;
            flex-wrap: wrap;
          "
        >
          <NInput
            v-model:value="searchText"
            size="small"
            clearable
            placeholder="搜索数据集标题、图源或格式…"
            style="max-width: 220px"
          >
            <template #prefix>
              <SmkIcon name="search" :size="14" style="color: var(--smk-text-3)" />
            </template>
          </NInput>
          <div
            class="smk-seg-track"
            style="grid-template-columns: repeat(3, auto); border: 1px solid var(--smk-border)"
          >
            <button
              v-for="opt in [
                { k: 'all', label: '全部' },
                { k: 'tiles', label: '影像瓦片' },
                { k: 'terrain', label: '3D 地形' },
              ]"
              :key="opt.k"
              type="button"
              class="smk-seg-btn"
              :class="{ 'is-active': kindFilter === opt.k }"
              @click="kindFilter = opt.k as typeof kindFilter"
            >
              {{ opt.label }}
            </button>
          </div>
        </div>

        <div style="flex: 1; min-height: 0; overflow: hidden">
          <NDataTable
            class="smk-ds-table"
            :columns="columns"
            :data="filteredDatasets"
            :loading="loading"
            table-layout="fixed"
            size="small"
            flex-height
            style="height: 100%"
          />
        </div>
      </div>

      <!-- 右侧多图层离线瓦片预览（2D） / Cesium 3D 地形预览视口 -->
      <div
        class="smk-surface-card"
        style="padding: 0; display: flex; flex-direction: column; min-height: 0; overflow: hidden"
      >
        <CesiumTerrainPreview
          v-if="activeTerrainPreview && serverStatus.localUrl"
          :terrain="activeTerrainPreview"
          :http-base-url="serverStatus.localUrl"
          :tile-datasets="tileOnlyDatasets"
          @close="closeTerrainPreview"
          @copy-url="void copyServiceUrlForDataset(activeTerrainPreview, 'terrainUrl')"
          @copy-code="void copyServiceUrlForDataset(activeTerrainPreview, 'terrainCode')"
        />

        <!-- 2D 离线瓦片叠加预览（保留 MapLibre 实例避免切换重建） -->
        <div
          v-show="!activeTerrainPreview"
          style="display: flex; flex-direction: column; height: 100%; min-height: 0; overflow: hidden"
        >
        <!-- 顶部控制条 -->
        <div
          style="
            padding: 10px 14px;
            border-bottom: 1px solid var(--smk-border);
            display: flex;
            flex-direction: column;
            gap: 8px;
            flex-shrink: 0;
          "
        >
          <div style="display: flex; align-items: center; justify-content: space-between; gap: 10px">
            <div style="display: flex; align-items: center; gap: 8px; min-width: 0">
              <SmkIcon name="layers" :size="15" style="color: var(--smk-accent)" />
              <NText strong style="overflow: hidden; text-overflow: ellipsis; white-space: nowrap">
                {{
                  activePreviewItems.length === 0
                    ? '离线瓦片叠加预览'
                    : activePreviewItems.length === 1
                      ? primaryDataset?.title
                      : `同屏叠加 ${activePreviewItems.length} 个离线数据集`
                }}
              </NText>
            </div>

            <NSpace align="center" :wrap="false" :size="8">
              <NSwitch
                :value="compareLive"
                size="small"
                :disabled="activePreviewItems.length === 0"
                @update:value="onToggleCompareLive"
              />
              <NText depth="3" style="font-size: 12px" class="smk-nowrap">对比在线</NText>
              <NButton size="tiny" secondary class="smk-nowrap" @click="resetPreviewView">
                <template #icon><SmkIcon name="rotate-ccw" :size="12" /></template>
                恢复视角
              </NButton>
            </NSpace>
          </div>

          <!-- 在线对比配置条 -->
          <div
            v-if="compareLive && activePreviewItems.length > 0"
            style="
              display: flex;
              align-items: center;
              gap: 8px;
              padding: 6px 8px;
              border-radius: 7px;
              background: var(--smk-surface-2);
              border: 1px solid var(--smk-border);
            "
          >
            <NTag size="tiny" :bordered="false" :type="compareOnTop ? 'info' : 'default'" class="smk-nowrap">
              {{ compareOnTop ? '在线置顶' : '在线底图' }}
            </NTag>
            <NSelect
              :value="effectiveCompareSourceId"
              size="tiny"
              filterable
              :options="compareSourceOptions"
              style="flex: 1; min-width: 140px"
              @update:value="(v: string) => (compareSourceId = v)"
            />
            <template v-if="compareOnTop">
              <span style="font-size: 11px; color: var(--smk-text-3); white-space: nowrap">
                注记透明
              </span>
              <NSlider
                :value="Math.round(compareLiveOpacity * 100)"
                :min="10"
                :max="100"
                :step="5"
                :tooltip="false"
                style="width: 78px"
                @update:value="(v: number) => (compareLiveOpacity = v / 100)"
              />
              <span class="smk-mono" style="font-size: 10.5px; color: var(--smk-text-2); width: 32px; text-align: right">
                {{ Math.round(compareLiveOpacity * 100) }}%
              </span>
            </template>
            <span
              v-else
              style="font-size: 11px; color: var(--smk-text-3); white-space: nowrap"
            >
              调下方离线层透明度即可透视对比
            </span>
          </div>
        </div>

        <div style="position: relative; flex: 1; min-height: 0">
          <div ref="mapEl" style="position: absolute; inset: 0" />

          <!-- 当前缩放级别指示 + 低于最小级别时的快速跳转提示 -->
          <div
            v-if="activePreviewItems.length > 0"
            class="smk-hud-pill"
            style="
              position: absolute;
              top: 10px;
              left: 12px;
              z-index: 6;
              padding: 4px 10px;
              display: inline-flex;
              align-items: center;
              gap: 8px;
              font-size: 11px;
            "
          >
            <span class="smk-mono" style="font-weight: 600; color: var(--smk-accent)">
              Z {{ currentZoom.toFixed(1) }}
            </span>
            <template v-if="belowMinZoom">
              <span style="color: var(--smk-amber)">
                低于最小级别 z{{ lowestLoadedMinZoom }}
              </span>
              <NButton text size="tiny" type="primary" @click="zoomToMinVisibleLevel">
                放大查看
              </NButton>
            </template>
          </div>

          <!-- 左下角悬浮：已叠加的离线数据集控制栈 -->
          <div
            v-if="activePreviewItems.length > 0"
            class="smk-hud-card"
            style="
              position: absolute;
              bottom: 12px;
              left: 12px;
              right: 12px;
              max-width: 440px;
              max-height: 230px;
              overflow-y: auto;
              padding: 9px 11px;
              display: flex;
              flex-direction: column;
              gap: 7px;
            "
          >
            <div style="display: flex; align-items: center; justify-content: space-between; gap: 8px">
              <span style="font-size: 11px; font-weight: 600; color: var(--smk-text-2)">
                离线叠加层（{{ activePreviewItems.length }} 层，上层覆盖下层）
              </span>
              <NButton
                v-if="activePreviewItems.length > 1"
                text
                size="tiny"
                type="error"
                @click="clearPreviewLayers"
              >
                全部清空
              </NButton>
            </div>

            <div
              v-for="({ layer, dataset }, idx) in activePreviewItems"
              :key="dataset.id"
              class="smk-ds-layer-item"
            >
              <div style="display: flex; align-items: center; justify-content: space-between; gap: 6px">
                <div style="min-width: 0; flex: 1">
                  <div
                    style="
                      font-size: 12px;
                      font-weight: 600;
                      color: var(--smk-text);
                      overflow: hidden;
                      text-overflow: ellipsis;
                      white-space: nowrap;
                    "
                    :style="{ opacity: layer.visible ? 1 : 0.45 }"
                    :title="dataset.title"
                  >
                    {{ dataset.title }}
                  </div>
                  <div class="smk-mono" style="font-size: 10.5px; color: var(--smk-text-3)">
                    {{
                      isMbtilesPath(dataset.path)
                        ? 'MBTiles'
                        : `散文件 ${formatTileLayoutShort(dataset.tileLayout)}`
                    }}
                    · z{{ dataset.minZoom ?? 0 }}–z{{ dataset.maxZoom ?? 0 }} ·
                    {{ (dataset.format ?? 'png').toUpperCase() }} · {{ dataset.datum ?? 'WGS84' }}
                  </div>
                </div>

                <div style="display: inline-flex; align-items: center; gap: 2px; flex-shrink: 0">
                  <NTooltip trigger="hover">
                    <template #trigger>
                      <button
                        type="button"
                        class="smk-ds-mini-btn"
                        aria-label="定位到此数据集"
                        @click="fitDatasetBounds(dataset)"
                      >
                        <SmkIcon name="location" :size="13" />
                      </button>
                    </template>
                    定位到此数据集范围
                  </NTooltip>
                  <button
                    type="button"
                    class="smk-ds-mini-btn"
                    :aria-label="layer.visible ? '隐藏图层' : '显示图层'"
                    :title="layer.visible ? '隐藏图层' : '显示图层'"
                    @click="setLayerVisible(dataset.id, !layer.visible)"
                  >
                    <SmkIcon :name="layer.visible ? 'eye' : 'eye-off'" :size="13" />
                  </button>
                  <button
                    v-if="activePreviewItems.length > 1"
                    type="button"
                    class="smk-ds-mini-btn"
                    :disabled="idx === 0"
                    aria-label="上移一层"
                    title="上移（显示在上层）"
                    @click="moveLayer(dataset.id, -1)"
                  >
                    <SmkIcon name="chevron-up" :size="13" />
                  </button>
                  <button
                    v-if="activePreviewItems.length > 1"
                    type="button"
                    class="smk-ds-mini-btn"
                    :disabled="idx === activePreviewItems.length - 1"
                    aria-label="下移一层"
                    title="下移（显示在下层）"
                    @click="moveLayer(dataset.id, 1)"
                  >
                    <SmkIcon name="chevron-down" :size="13" />
                  </button>
                  <button
                    type="button"
                    class="smk-ds-mini-btn is-danger"
                    aria-label="移除预览层"
                    title="移除"
                    @click="removeLayer(dataset.id)"
                  >
                    <SmkIcon name="x" :size="13" />
                  </button>
                </div>
              </div>

              <div style="display: flex; align-items: center; gap: 8px; margin-top: 4px">
                <span style="font-size: 10.5px; color: var(--smk-text-3); white-space: nowrap">
                  透明度
                </span>
                <NSlider
                  :value="Math.round(layer.opacity * 100)"
                  :min="5"
                  :max="100"
                  :step="5"
                  :tooltip="false"
                  style="flex: 1"
                  @update:value="(v: number) => setLayerOpacity(dataset.id, v / 100)"
                />
                <span
                  class="smk-mono"
                  style="font-size: 10.5px; color: var(--smk-text-2); width: 32px; text-align: right"
                >
                  {{ Math.round(layer.opacity * 100) }}%
                </span>
              </div>
            </div>
          </div>

          <div
            v-if="activePreviewItems.length === 0"
            style="
              position: absolute;
              inset: 0;
              display: flex;
              align-items: center;
              justify-content: center;
              pointer-events: none;
            "
          >
            <div class="smk-hud-card" style="padding: 20px 26px">
              <NEmpty description="点击左侧影像的「预览/+叠加」或 3D 地形的「3D 预览」即可查验效果" />
            </div>
          </div>
        </div>
        </div>
      </div>
    </div>

    <!-- 外部瓦片 / 地形零拷贝纳管弹窗 -->
    <NModal
      v-model:show="importModalOpen"
      preset="dialog"
      :title="
        importKind === 'dir'
          ? '导入本地瓦片目录（多结构兼容）'
          : importKind === 'mbtiles'
            ? '导入已有 MBTiles 文件'
            : '导入已有 Cesium 3D 地形目录 (.terrain)'
      "
    >
      <div style="display: flex; flex-direction: column; gap: 12px; padding-top: 4px">
        <div
          class="smk-mono"
          style="
            font-size: 11px;
            color: var(--smk-text-2);
            padding: 7px 10px;
            background: var(--smk-surface-2);
            border: 1px solid var(--smk-border);
            border-radius: 7px;
            word-break: break-all;
          "
        >
          {{ importPath }}
        </div>
        <div>
          <div style="font-size: 12px; font-weight: 600; color: var(--smk-text-2); margin-bottom: 4px">
            数据集显示名称
          </div>
          <NInput v-model:value="importTitle" size="small" placeholder="输入便于辨识的名称" />
        </div>
        <div v-if="importKind === 'dir'">
          <div style="font-size: 12px; font-weight: 600; color: var(--smk-text-2); margin-bottom: 4px">
            目录结构（可按下方推算经纬度核对是否选对）
          </div>
          <NSelect v-model:value="importLayout" size="small" :options="tileLayoutOptions" />
          <div
            v-if="importPreviewLoading"
            style="margin-top: 6px; font-size: 11.5px; color: var(--smk-text-3)"
          >
            正在抽样识别目录结构与地理范围…
          </div>
          <NAlert
            v-else-if="importPreviewError"
            type="error"
            :bordered="false"
            size="small"
            style="margin-top: 6px"
          >
            {{ importPreviewError }}
          </NAlert>
          <div
            v-else-if="importPreview"
            style="
              margin-top: 8px;
              padding: 8px 10px;
              border-radius: 7px;
              background: var(--smk-surface-2);
              border: 1px solid var(--smk-border);
              display: flex;
              flex-direction: column;
              gap: 5px;
              font-size: 11.5px;
            "
          >
            <div style="display: flex; align-items: center; gap: 6px; flex-wrap: wrap">
              <NTag size="tiny" :bordered="false" type="info" class="smk-mono">
                {{ formatTileLayoutShort(importPreview.layout) }}
              </NTag>
              <NTag size="tiny" :bordered="false" class="smk-mono">
                z{{ importPreview.minZoom ?? 0 }}–z{{ importPreview.maxZoom ?? 0 }}
              </NTag>
              <NTag v-if="importPreview.format" size="tiny" :bordered="false" class="smk-mono">
                {{ importPreview.format.toUpperCase() }}
              </NTag>
              <span style="color: var(--smk-text-3)">{{ importPreview.detectionNote }}</span>
            </div>
            <div class="smk-mono" style="font-size: 11px; color: var(--smk-text-2)">
              推算范围：{{ formatBoundsText(importPreview.bounds) }}
            </div>
            <NAlert
              v-if="importPreview.warning"
              type="warning"
              :bordered="false"
              size="small"
              style="margin-top: 2px"
            >
              {{ importPreview.warning }}
            </NAlert>
          </div>
        </div>
        <div v-if="importKind !== 'terrain'">
          <div style="font-size: 12px; font-weight: 600; color: var(--smk-text-2); margin-bottom: 4px">
            瓦片坐标基准（决定拼接导出时是否启用 GCJ-02 纠偏）
          </div>
          <NSelect
            v-model:value="importDatum"
            size="small"
            :options="[
              { label: 'WGS84（谷歌 / Esri / 天地图 / OSM 等标准坐标）', value: 'WGS84' },
              { label: 'GCJ02（高德 / 腾讯等火星偏移坐标，导出支持纠偏至 WGS84）', value: 'GCJ02' },
            ]"
          />
        </div>
        <NText depth="3" style="font-size: 11.5px">
          采用零拷贝纳管，仅扫描级别与空间范围并写入索引，不复制也不修改原文件。
        </NText>
      </div>
      <template #action>
        <NButton size="small" secondary @click="importModalOpen = false">取消</NButton>
        <NButton
          size="small"
          type="primary"
          :loading="importing"
          :disabled="importKind === 'dir' && Boolean(importPreviewError)"
          @click="submitImport"
        >
          扫描并纳管
        </NButton>
      </template>
    </NModal>

    <!-- 安全删除确认弹窗 -->
    <NModal v-model:show="deleteModalOpen" preset="dialog" title="移除离线数据集">
      <div v-if="deleteTarget" style="display: flex; flex-direction: column; gap: 10px; padding-top: 4px">
        <NText>
          确定要从数据集列表中移除 <strong>{{ deleteTarget.title }}</strong> 吗？
        </NText>
        <div
          class="smk-mono"
          style="
            font-size: 11px;
            color: var(--smk-text-3);
            padding: 6px 9px;
            background: var(--smk-surface-2);
            border: 1px solid var(--smk-border);
            border-radius: 6px;
            word-break: break-all;
          "
        >
          {{ deleteTarget.path }}
        </div>
        <NCheckbox v-if="datasetExists(deleteTarget)" v-model:checked="deleteFilesChecked">
          同时永久删除磁盘上的原始瓦片文件 / 目录（不勾选仅移除索引记录）
        </NCheckbox>
        <NText v-else depth="3" style="font-size: 12px">
          磁盘路径已不存在，本次操作仅清理索引中的失效记录。
        </NText>
      </div>
      <template #action>
        <NButton size="small" secondary @click="deleteModalOpen = false">取消</NButton>
        <NButton size="small" type="error" :loading="deleting" @click="confirmDeleteDataset">
          {{ deleteFilesChecked ? '删除记录并删文件' : '仅移除记录' }}
        </NButton>
      </template>
    </NModal>

    <!-- 大图拼接导出弹窗 -->
    <ExportMosaicModal
      v-model:show="exportModalOpen"
      :dataset="exportTargetDataset"
    />
  </div>
</template>

<style scoped>
.smk-srv-pill {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  height: 30px;
  padding: 0 8px 0 10px;
  border-radius: 8px;
  background: var(--smk-surface);
  border: 1px solid var(--smk-border);
  transition: border-color 0.15s ease, background-color 0.15s ease;
}

.smk-srv-pill.is-on {
  border-color: rgba(16, 185, 129, 0.35);
  background: rgba(16, 185, 129, 0.05);
}

.smk-srv-dot {
  width: 7px;
  height: 7px;
  border-radius: 999px;
  background: var(--smk-text-3);
  opacity: 0.45;
  flex-shrink: 0;
}

.smk-srv-dot.is-on {
  background: #10b981;
  opacity: 1;
  box-shadow: 0 0 0 3px rgba(16, 185, 129, 0.18);
}

.smk-srv-url {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 2px 7px;
  border-radius: 6px;
  border: 1px solid var(--smk-border);
  background: var(--smk-surface);
  color: var(--smk-accent);
  font-size: 11px;
  font-weight: 600;
  cursor: pointer;
}

.smk-srv-url:hover {
  border-color: var(--smk-accent);
  background: var(--smk-accent-soft);
}

.smk-srv-links {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 8px 9px;
  border-radius: 7px;
  background: var(--smk-surface-2);
  border: 1px solid var(--smk-border);
}

.smk-srv-link-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
}

.smk-ds-layer-item {
  padding: 6px 8px;
  border-radius: 7px;
  background: var(--smk-surface);
  border: 1px solid var(--smk-border);
}

.smk-ds-mini-btn {
  width: 22px;
  height: 22px;
  border: none;
  border-radius: 5px;
  background: transparent;
  color: var(--smk-text-2);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  transition: background-color 0.12s ease, color 0.12s ease;
}

.smk-ds-mini-btn:hover:not(:disabled) {
  background: var(--smk-surface-2);
  color: var(--smk-text);
}

.smk-ds-mini-btn:disabled {
  opacity: 0.35;
  cursor: not-allowed;
}

.smk-ds-mini-btn.is-danger:hover {
  background: var(--smk-crimson-soft);
  color: var(--smk-crimson);
}

.smk-ds-table :deep(.n-data-table-th),
.smk-ds-table :deep(.n-data-table-td) {
  padding: 8px 8px;
}

.smk-ds-table :deep(.n-data-table-th:first-child),
.smk-ds-table :deep(.n-data-table-td:first-child) {
  padding-left: 12px;
  overflow: hidden;
}

.smk-ds-table :deep(.n-data-table-th:last-child),
.smk-ds-table :deep(.n-data-table-td:last-child) {
  padding-right: 10px;
}

.smk-ds-name-cell {
  display: flex;
  align-items: center;
  gap: 5px;
  min-width: 0;
  width: 100%;
  cursor: default;
}

.smk-ds-name-text {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
</style>
