<script setup lang="ts">
import { onActivated, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import maplibregl from 'maplibre-gl'
import 'maplibre-gl/dist/maplibre-gl.css'
import { TerraDraw, TerraDrawRectangleMode } from 'terra-draw'
import { TerraDrawMapLibreGLAdapter } from 'terra-draw-maplibre-gl-adapter'
import { useMapStore } from '@/stores/map'
import { useSourcesStore } from '@/stores/sources'
import { useSettingsStore } from '@/stores/settings'
import { isTauriRuntime } from '@/api/invoke'
import { smkUrl } from '@/utils/smkUrl'
import {
  areaToGeoJsonFeatures,
  computeAreaBbox,
  convertBbox,
  convertPoint,
  type AreaItem,
} from '@/utils/area'
import type { Datum } from '@/api/types'
import { tileOf } from '@/utils/tile'
import type { DrawMode } from './DrawToolbar.vue'

const props = defineProps<{
  activeMode: DrawMode
}>()

const emit = defineEmits<{
  ready: [map: maplibregl.Map]
  'update:activeMode': [mode: DrawMode]
  tileGridWarning: [msg: string]
}>()

const DEFAULT_CENTER: [number, number] = [116.397428, 39.90923]
const DEFAULT_ZOOM = 10.5

const mapStore = useMapStore()
const sourcesStore = useSourcesStore()
const settingsStore = useSettingsStore()
const container = ref<HTMLDivElement | null>(null)
let map: maplibregl.Map | null = null
let mapReady = false
let draw: TerraDraw | null = null

function previewTileUrl(sourceId: string): string {
  if (isTauriRuntime()) {
    return smkUrl(`/live/${sourceId}/{z}/{x}/{y}`)
  }
  if (sourceId === 'google-terrain') {
    return 'https://mt1.google.com/maps/vt?lyrs=p&hl=zh-CN&gl=CN&x={x}&y={y}&z={z}'
  }
  if (sourceId === 'google-satellite') {
    return 'https://mt1.google.com/maps/vt?lyrs=s&hl=zh-CN&gl=CN&x={x}&y={y}&z={z}'
  }
  if (sourceId === 'google-label') {
    return 'https://mt1.google.com/maps/vt?lyrs=h&hl=zh-CN&gl=CN&x={x}&y={y}&z={z}'
  }
  if (sourceId === 'esri-world-boundaries') {
    return 'https://server.arcgisonline.com/ArcGIS/rest/services/Reference/World_Boundaries_and_Places/MapServer/tile/{z}/{y}/{x}'
  }
  if (sourceId.includes('satellite') || sourceId.includes('imagery') || sourceId.includes('img')) {
    return 'https://server.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/{z}/{y}/{x}'
  }
  return 'https://tile.openstreetmap.org/{z}/{x}/{y}.png'
}

/**
 * 增量同步底图与叠加图层栈：
 * - 仅增删发生变化的图层，切换叠加或拖拽透明度滑块时不重刷底图，彻底消除白屏闪烁；
 * - 严格保持叠放顺序（底图 -> 下层叠加 -> 上层叠加 -> 选区与网格）。
 */
function syncBaseAndOverlays(): void {
  if (!map || !mapReady) return

  const desired: Array<{ key: string; sourceId: string; opacity: number }> = []
  const seen = new Set<string>()

  if (mapStore.baseSourceId) {
    const key = `smk-raster-${mapStore.baseSourceId}`
    desired.push({ key, sourceId: mapStore.baseSourceId, opacity: 1 })
    seen.add(key)
  }

  // overlayLayers[0] 在 UI 中位于最顶层，因此按逆序从下往上叠加
  const overlaysBottomToTop = [...mapStore.overlayLayers].reverse()
  for (const ov of overlaysBottomToTop) {
    if (!ov.visible) continue
    const key = `smk-raster-${ov.sourceId}`
    if (seen.has(key)) continue
    desired.push({ key, sourceId: ov.sourceId, opacity: ov.opacity })
    seen.add(key)
  }

  const desiredKeys = new Set(desired.map((d) => d.key))
  const style = map.getStyle()
  for (const layer of style.layers ?? []) {
    if (layer.id.startsWith('smk-raster-') && !desiredKeys.has(layer.id)) {
      map.removeLayer(layer.id)
    }
  }
  for (const srcId of Object.keys(style.sources ?? {})) {
    if (srcId.startsWith('smk-raster-') && !desiredKeys.has(srcId)) {
      map.removeSource(srcId)
    }
  }

  const anchorBefore = map.getLayer('smk-areas-fill') ? 'smk-areas-fill' : undefined

  for (const item of desired) {
    if (!map.getSource(item.key)) {
      const info = sourcesStore.findById(item.sourceId)
      map.addSource(item.key, {
        type: 'raster',
        tiles: [previewTileUrl(item.sourceId)],
        tileSize: info?.tileSize ?? 256,
        minzoom: info?.zoom[0] ?? 0,
        maxzoom: info?.zoom[1] ?? 22,
      })
    }
    if (!map.getLayer(item.key)) {
      map.addLayer(
        {
          id: item.key,
          type: 'raster',
          source: item.key,
          paint: { 'raster-opacity': item.opacity },
        },
        anchorBefore,
      )
    } else {
      map.setPaintProperty(item.key, 'raster-opacity', item.opacity)
    }
  }

  // 按 desired 顺序依次排布到 anchorBefore 之前（最后调用的排在最上面）
  for (const item of desired) {
    if (map.getLayer(item.key)) {
      map.moveLayer(item.key, anchorBefore)
    }
  }
}

function syncAreasLayer(): void {
  if (!map || !mapReady) return
  const src = map.getSource('smk-areas') as maplibregl.GeoJSONSource | undefined
  if (!src) return
  const active = mapStore.activeArea
  const features =
    active && active.visible ? areaToGeoJsonFeatures(active, mapStore.displayDatum) : []
  src.setData({ type: 'FeatureCollection', features })
}

const AREA_FILL_COLOR = '#FFD60A'
const AREA_LINE_COLOR = '#FFD60A'
const AREA_CASING_COLOR = '#0B1220'
const GRID_LINE_COLOR = '#FF3B30'
const GRID_CASING_COLOR = '#090D16'
const MAX_MERCATOR_LAT = 85.0511

function syncAreaColors(): void {
  if (!map || !mapReady) return
  if (map.getLayer('smk-areas-fill')) {
    map.setPaintProperty('smk-areas-fill', 'fill-color', AREA_FILL_COLOR)
    map.setPaintProperty('smk-areas-fill', 'fill-opacity', settingsStore.isDark ? 0.08 : 0.06)
  }
  if (map.getLayer('smk-areas-casing')) {
    map.setPaintProperty('smk-areas-casing', 'line-color', AREA_CASING_COLOR)
  }
  if (map.getLayer('smk-areas-line')) {
    map.setPaintProperty('smk-areas-line', 'line-color', AREA_LINE_COLOR)
  }
}

function updateTileGrid(): void {
  if (!map || !mapReady) return
  const src = map.getSource('smk-tile-grid') as maplibregl.GeoJSONSource | undefined
  if (!src) return
  if (!mapStore.tileGridEnabled) {
    src.setData({ type: 'FeatureCollection', features: [] })
    emit('tileGridWarning', '')
    return
  }

  const z = Math.max(0, Math.min(20, Math.floor(map.getZoom())))
  const bounds = map.getBounds()
  const sw = tileOf(bounds.getWest(), bounds.getSouth(), z)
  const ne = tileOf(bounds.getEast(), bounds.getNorth(), z)
  const cols = ne.x - sw.x + 1
  const rows = sw.y - ne.y + 1
  if (cols * rows > 2000 || cols < 0 || rows < 0) {
    src.setData({ type: 'FeatureCollection', features: [] })
    emit('tileGridWarning', '视口内瓦片超过 2000 个，请放大查看网格')
    return
  }

  emit('tileGridWarning', '')
  const n = 2 ** z
  const toLng = (x: number) => (x / n) * 360 - 180
  const toLat = (y: number) => {
    const rad = Math.PI * (1 - (2 * y) / n)
    return (Math.atan(Math.sinh(rad)) * 180) / Math.PI
  }

  const lines: GeoJSON.Feature<GeoJSON.LineString>[] = []
  for (let x = sw.x; x <= ne.x + 1; x += 1) {
    const lng = toLng(x)
    lines.push({
      type: 'Feature',
      properties: {},
      geometry: {
        type: 'LineString',
        coordinates: [
          [lng, toLat(ne.y)],
          [lng, toLat(sw.y + 1)],
        ],
      },
    })
  }
  for (let y = ne.y; y <= sw.y + 1; y += 1) {
    const lat = toLat(y)
    lines.push({
      type: 'Feature',
      properties: {},
      geometry: {
        type: 'LineString',
        coordinates: [
          [toLng(sw.x), lat],
          [toLng(ne.x + 1), lat],
        ],
      },
    })
  }
  src.setData({ type: 'FeatureCollection', features: lines })
}

function safePadding(base: { top: number; bottom: number; left: number; right: number }) {
  const w = container.value?.clientWidth ?? 1280
  const h = container.value?.clientHeight ?? 800
  const horizNeed = base.left + base.right
  const vertNeed = base.top + base.bottom
  const horizScale = horizNeed >= w - 180 ? Math.max(0.15, (w - 180) / horizNeed) : 1
  const vertScale = vertNeed >= h - 160 ? Math.max(0.15, (h - 160) / vertNeed) : 1
  return {
    top: Math.round(base.top * vertScale),
    bottom: Math.round(base.bottom * vertScale),
    left: Math.round(base.left * horizScale),
    right: Math.round(base.right * horizScale),
  }
}

function zoomToBbox(bbox: [number, number, number, number], datum: Datum = 'WGS84'): void {
  if (!map) return
  const [rawW, , rawE] = bbox
  const isGlobal = rawE - rawW >= 350
  if (isGlobal) {
    map.fitBounds(
      [
        [-180, -85],
        [180, 85],
      ],
      {
        padding: safePadding({ top: 68, bottom: 84, left: 44, right: 44 }),
        duration: 450,
        bearing: 0,
        pitch: 0,
      },
    )
    return
  }
  const [w, s, e, n] = convertBbox(bbox, datum, mapStore.displayDatum)
  map.fitBounds(
    [
      [w, s],
      [e, n],
    ],
    {
      padding: safePadding({ top: 76, bottom: 92, left: 52, right: 52 }),
      duration: 450,
      maxZoom: 15,
      bearing: 0,
      pitch: 0,
    },
  )
}

function resetView(): void {
  if (!map) return
  map.easeTo({
    center: convertPoint(DEFAULT_CENTER, 'GCJ02', mapStore.displayDatum),
    zoom: DEFAULT_ZOOM,
    bearing: 0,
    pitch: 0,
    duration: 450,
  })
}

function zoomToArea(area: AreaItem): void {
  const bbox = computeAreaBbox(area.geometry)
  if (!bbox) return
  zoomToBbox(bbox, area.datum)
}

function deleteSelectedDrawFeatures(): void {
  let removedSketch = false
  if (draw) {
    const snapshot = draw.getSnapshot()
    const selectedIds = snapshot
      .filter((f) => Boolean(f.properties?.selected))
      .map((f) => f.id)
      .filter((id): id is string | number => id !== undefined)
    if (selectedIds.length > 0) {
      draw.removeFeatures(selectedIds)
      removedSketch = true
    } else if (snapshot.length > 0) {
      draw.clear()
      removedSketch = true
    }
  }
  if (!removedSketch && mapStore.activeArea) {
    mapStore.clearArea()
  }
}

defineExpose({ zoomToArea, zoomToBbox, resetView, deleteSelectedDrawFeatures })

watch(
  () => props.activeMode,
  (mode) => {
    if (!draw) return
    draw.setMode(mode)
  },
)

watch(
  [() => mapStore.baseSourceId, () => mapStore.overlayLayers],
  () => syncBaseAndOverlays(),
  { deep: true },
)

let settledSourceId: string | null = mapStore.baseSourceId
let settledDatum: Datum = mapStore.displayDatum

watch(
  [() => mapStore.baseSourceId, () => mapStore.displayDatum],
  ([nextSourceId, nextDatum]) => {
    const prevSourceId = settledSourceId
    const prevDatum = settledDatum
    settledSourceId = nextSourceId
    settledDatum = nextDatum
    if (!map || !mapReady) return
    // 仅在用户主动切换不同基准底图时平移视口中心，避免首屏异步加载图源时产生视口跳动
    if (prevSourceId !== nextSourceId && prevDatum !== nextDatum) {
      const c = map.getCenter()
      const shifted = convertPoint([c.lng, c.lat], prevDatum, nextDatum)
      map.jumpTo({ center: shifted })
    }
  },
)

watch(
  [() => mapStore.activeArea, () => mapStore.displayDatum],
  () => syncAreasLayer(),
  { deep: true },
)

watch(() => settingsStore.isDark, () => syncAreaColors())

watch(() => mapStore.tileGridEnabled, () => updateTileGrid())

watch(
  () => mapStore.pendingFocusArea,
  (area) => {
    if (area) {
      zoomToArea(area)
      mapStore.pendingFocusArea = null
    }
  },
)

watch(
  () => mapStore.pendingFocusBbox,
  (req) => {
    if (req) {
      zoomToBbox(req.bbox, req.datum)
      mapStore.pendingFocusBbox = null
    }
  },
)

let resizeObserver: ResizeObserver | null = null

onMounted(() => {
  if (!container.value) return
  resizeObserver = new ResizeObserver(() => {
    map?.resize()
  })
  resizeObserver.observe(container.value)
  map = new maplibregl.Map({
    container: container.value,
    renderWorldCopies: false,
    attributionControl: false,
    style: {
      version: 8,
      sources: {},
      layers: [
        {
          id: 'bg',
          type: 'background',
          paint: { 'background-color': '#000000', 'background-opacity': 0 },
        },
      ],
    },
    center: DEFAULT_CENTER,
    zoom: DEFAULT_ZOOM,
  })
  map.addControl(new maplibregl.AttributionControl({ compact: true }), 'top-right')

  map.on('mousemove', (e) => {
    const lng = Math.max(-180, Math.min(180, e.lngLat.lng))
    const lat = Math.max(-MAX_MERCATOR_LAT, Math.min(MAX_MERCATOR_LAT, e.lngLat.lat))
    mapStore.cursorLngLat = [lng, lat]
  })

  map.on('moveend', () => {
    if (!map) return
    mapStore.currentZoom = map.getZoom()
    updateTileGrid()
  })

  map.on('load', () => {
    if (!map) return
    mapReady = true

    map.addSource('smk-areas', {
      type: 'geojson',
      data: { type: 'FeatureCollection', features: [] },
    })
    map.addLayer({
      id: 'smk-areas-fill',
      type: 'fill',
      source: 'smk-areas',
      paint: {
        'fill-color': AREA_FILL_COLOR,
        'fill-opacity': settingsStore.isDark ? 0.08 : 0.06,
      },
    })

    map.addSource('smk-tile-grid', {
      type: 'geojson',
      data: { type: 'FeatureCollection', features: [] },
    })
    map.addLayer({
      id: 'smk-tile-grid-casing',
      type: 'line',
      source: 'smk-tile-grid',
      paint: {
        'line-color': GRID_CASING_COLOR,
        'line-width': 3.2,
        'line-opacity': 0.58,
      },
    })
    map.addLayer({
      id: 'smk-tile-grid-line',
      type: 'line',
      source: 'smk-tile-grid',
      paint: {
        'line-color': GRID_LINE_COLOR,
        'line-width': 1.8,
        'line-opacity': 0.95,
      },
    })

    map.addLayer({
      id: 'smk-areas-casing',
      type: 'line',
      source: 'smk-areas',
      layout: {
        'line-join': 'round',
        'line-cap': 'round',
      },
      paint: {
        'line-color': AREA_CASING_COLOR,
        'line-width': 7,
        'line-opacity': 0.88,
      },
    })
    map.addLayer({
      id: 'smk-areas-line',
      type: 'line',
      source: 'smk-areas',
      layout: {
        'line-join': 'round',
        'line-cap': 'round',
      },
      paint: {
        'line-color': AREA_LINE_COLOR,
        'line-width': 3.5,
        'line-opacity': 1,
      },
    })

    syncBaseAndOverlays()
    syncAreasLayer()

    draw = new TerraDraw({
      adapter: new TerraDrawMapLibreGLAdapter({ map }),
      modes: [
        new TerraDrawRectangleMode({
          styles: {
            fillColor: AREA_FILL_COLOR,
            fillOpacity: 0.1,
            outlineColor: AREA_LINE_COLOR,
            outlineOpacity: 1,
            outlineWidth: 3.5,
          },
        }),
      ],
    })
    draw.start()

    draw.on('finish', (id) => {
      if (!draw) return
      const feat = draw.getSnapshotFeature(id)
      if (feat && feat.geometry.type === 'Polygon') {
        const rawCoords = feat.geometry.coordinates as [number, number][][]
        const outer = rawCoords[0] ?? []
        let minLng = Infinity
        let maxLng = -Infinity
        let minLat = Infinity
        let maxLat = -Infinity
        for (const pt of outer) {
          const lng = Math.max(-180, Math.min(180, pt[0]))
          const lat = Math.max(-MAX_MERCATOR_LAT, Math.min(MAX_MERCATOR_LAT, pt[1]))
          if (lng < minLng) minLng = lng
          if (lng > maxLng) maxLng = lng
          if (lat < minLat) minLat = lat
          if (lat > maxLat) maxLat = lat
        }
        if (maxLng > minLng && maxLat > minLat) {
          const ring: [number, number][] =
            maxLng - minLng > 180
              ? [
                  [minLng, minLat],
                  [(minLng + maxLng) / 2, minLat],
                  [maxLng, minLat],
                  [maxLng, maxLat],
                  [(minLng + maxLng) / 2, maxLat],
                  [minLng, maxLat],
                  [minLng, minLat],
                ]
              : [
                  [minLng, minLat],
                  [maxLng, minLat],
                  [maxLng, maxLat],
                  [minLng, maxLat],
                  [minLng, minLat],
                ]
          mapStore.setActiveArea({
            id: `draw-${Date.now()}`,
            label: '手绘矩形区域',
            datum: mapStore.displayDatum,
            geometry: { polygons: [[ring]] },
            bufferTiles: 0,
            visible: true,
            selected: true,
          })
        }
        draw.removeFeatures([id])
        emit('update:activeMode', 'static')
      }
    })

    if (mapStore.pendingFocusArea) {
      zoomToArea(mapStore.pendingFocusArea)
      mapStore.pendingFocusArea = null
    } else if (mapStore.pendingFocusBbox) {
      zoomToBbox(mapStore.pendingFocusBbox.bbox, mapStore.pendingFocusBbox.datum)
      mapStore.pendingFocusBbox = null
    }

    emit('ready', map)
  })
})

onActivated(() => {
  map?.resize()
})

onBeforeUnmount(() => {
  resizeObserver?.disconnect()
  resizeObserver = null
  mapReady = false
  draw?.stop()
  draw = null
  map?.remove()
  map = null
})
</script>

<template>
  <div
    ref="container"
    :class="{ 'smk-blank-canvas': !mapStore.baseSourceId }"
    style="position: absolute; inset: 0"
  />
</template>
