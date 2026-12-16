import { computed, ref } from 'vue'
import { defineStore } from 'pinia'
import type { AreaItem } from '@/utils/area'
import type { Datum } from '@/api/types'
import { useSourcesStore } from './sources'

export interface OverlayLayerItem {
  sourceId: string
  opacity: number
  visible: boolean
}

export interface FocusBboxRequest {
  bbox: [number, number, number, number]
  datum: Datum
}

export const useMapStore = defineStore('map', () => {
  const sourcesStore = useSourcesStore()

  /** 当前画布预览底图（默认加载谷歌地形图；可为 null = 无底图 / 空白画布） */
  const baseSourceId = ref<string | null>('google-terrain')
  /** 仅作画布叠加预览的图层栈（数组第 0 项位于最顶层，支持透明度与顺序控制） */
  const overlayLayers = ref<OverlayLayerItem[]>([])
  /** 兼容视图：当前可见叠加层的图源 ID 列表（按自底向上渲染顺序） */
  const overlaySourceIds = computed<string[]>(() =>
    [...overlayLayers.value]
      .reverse()
      .filter((l) => l.visible)
      .map((l) => l.sourceId),
  )
  /** 严格单区域模式：每次启动默认不预选区域，保持画布干净 */
  const activeArea = ref<AreaItem | null>(null)
  /** 默认自动跟随当前画布图源（底图 + 可见叠加层）作为下载对象；手动增删后解除自动跟随 */
  const followCanvasSources = ref<boolean>(true)
  /** 下载图源列表（每个图源独立建任务，默认跟随当前图源） */
  const downloadSourceIds = ref<string[]>(['google-terrain'])

  const tileGridEnabled = ref(false)
  const cursorLngLat = ref<[number, number]>([116.397428, 39.90923])
  const currentZoom = ref<number>(11)
  const pendingFocusArea = ref<AreaItem | null>(null)
  const pendingFocusBbox = ref<FocusBboxRequest | null>(null)

  const baseSource = computed(() =>
    baseSourceId.value ? sourcesStore.findById(baseSourceId.value) : undefined,
  )

  const displayDatum = computed<Datum>(() => {
    const d = baseSource.value?.datum ?? 'WGS84'
    return d === 'CGCS2000' ? 'WGS84' : d
  })

  const areas = computed<AreaItem[]>(() => (activeArea.value ? [activeArea.value] : []))
  const selectedAreas = computed<AreaItem[]>(() => (activeArea.value ? [activeArea.value] : []))

  function getCanvasSourceIds(): string[] {
    const ids: string[] = []
    if (baseSourceId.value) ids.push(baseSourceId.value)
    for (const ov of overlaySourceIds.value) {
      if (!ids.includes(ov)) ids.push(ov)
    }
    return ids
  }

  function syncDownloadSourcesIfFollowing(): void {
    if (!followCanvasSources.value) return
    downloadSourceIds.value = getCanvasSourceIds()
  }

  function syncDownloadSourcesFromCanvas(): boolean {
    const ids = getCanvasSourceIds()
    if (ids.length === 0) return false
    followCanvasSources.value = true
    downloadSourceIds.value = ids
    return true
  }

  function setBaseSource(id: string | null): void {
    baseSourceId.value = id
    syncDownloadSourcesIfFollowing()
  }

  function toggleBaseSource(id: string): void {
    baseSourceId.value = baseSourceId.value === id ? null : id
    syncDownloadSourcesIfFollowing()
  }

  function setActiveArea(area: AreaItem | null): void {
    activeArea.value = area ? { ...area, selected: true, visible: true } : null
  }

  /** 兼容调用：在严格单区域模式下直接替换当前唯一区域 */
  function addArea(area: AreaItem): void {
    setActiveArea(area)
  }

  function clearArea(): void {
    activeArea.value = null
  }

  function removeArea(id?: string): void {
    if (!id || activeArea.value?.id === id) {
      activeArea.value = null
    }
  }

  function toggleOverlay(id: string, checked: boolean, defaultOpacity = 1): void {
    const exists = overlayLayers.value.some((x) => x.sourceId === id)
    if (checked) {
      if (!exists) {
        const clamped = Math.max(0.05, Math.min(1, defaultOpacity))
        overlayLayers.value = [
          { sourceId: id, opacity: clamped, visible: true },
          ...overlayLayers.value,
        ]
      }
    } else if (exists) {
      overlayLayers.value = overlayLayers.value.filter((x) => x.sourceId !== id)
    }
    syncDownloadSourcesIfFollowing()
  }

  function setOverlayOpacity(id: string, opacity: number): void {
    const clamped = Math.max(0.05, Math.min(1, opacity))
    const target = overlayLayers.value.find((x) => x.sourceId === id)
    if (target) target.opacity = clamped
  }

  function setOverlayVisible(id: string, visible: boolean): void {
    const target = overlayLayers.value.find((x) => x.sourceId === id)
    if (target) {
      target.visible = visible
      syncDownloadSourcesIfFollowing()
    }
  }

  function moveOverlay(id: string, delta: -1 | 1): void {
    const idx = overlayLayers.value.findIndex((x) => x.sourceId === id)
    if (idx < 0) return
    const nextIdx = idx + delta
    if (nextIdx < 0 || nextIdx >= overlayLayers.value.length) return
    const copy = [...overlayLayers.value]
    const [item] = copy.splice(idx, 1)
    if (!item) return
    copy.splice(nextIdx, 0, item)
    overlayLayers.value = copy
    syncDownloadSourcesIfFollowing()
  }

  function clearOverlays(): void {
    overlayLayers.value = []
    syncDownloadSourcesIfFollowing()
  }

  function toggleDownloadSource(id: string): void {
    followCanvasSources.value = false
    if (downloadSourceIds.value.includes(id)) {
      downloadSourceIds.value = downloadSourceIds.value.filter((x) => x !== id)
    } else {
      downloadSourceIds.value = [...downloadSourceIds.value, id]
    }
  }

  function addDownloadSource(id: string): void {
    followCanvasSources.value = false
    if (!downloadSourceIds.value.includes(id)) {
      downloadSourceIds.value = [...downloadSourceIds.value, id]
    }
  }

  function removeDownloadSource(id: string): void {
    followCanvasSources.value = false
    downloadSourceIds.value = downloadSourceIds.value.filter((x) => x !== id)
  }

  function requestFocusBbox(
    bbox: [number, number, number, number],
    datum: Datum = 'WGS84',
  ): void {
    pendingFocusBbox.value = {
      bbox: [...bbox] as [number, number, number, number],
      datum,
    }
  }

  return {
    baseSourceId,
    overlayLayers,
    overlaySourceIds,
    activeArea,
    followCanvasSources,
    downloadSourceIds,
    tileGridEnabled,
    cursorLngLat,
    currentZoom,
    pendingFocusArea,
    pendingFocusBbox,
    baseSource,
    displayDatum,
    areas,
    selectedAreas,
    setBaseSource,
    toggleBaseSource,
    syncDownloadSourcesFromCanvas,
    setActiveArea,
    addArea,
    clearArea,
    removeArea,
    toggleOverlay,
    setOverlayOpacity,
    setOverlayVisible,
    moveOverlay,
    clearOverlays,
    toggleDownloadSource,
    addDownloadSource,
    removeDownloadSource,
    requestFocusBbox,
  }
})
