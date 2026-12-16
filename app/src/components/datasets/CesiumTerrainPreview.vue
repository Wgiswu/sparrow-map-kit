<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { NButton, NSelect, NSlider, NSpace, NSpin, NSwitch, NTag, NText } from 'naive-ui'
import type * as CesiumTypes from '@cesium/engine'
import type { DatasetInfo } from '@/api/types'
import { useSourcesStore } from '@/stores/sources'
import { useSettingsStore } from '@/stores/settings'
import { smkUrl } from '@/utils/smkUrl'
import { notifyError } from '@/api/error'
import SmkIcon from '@/components/common/SmkIcon.vue'

const props = defineProps<{
  terrain: DatasetInfo
  httpBaseUrl: string
  tileDatasets: DatasetInfo[]
}>()

const emit = defineEmits<{
  (e: 'close'): void
  (e: 'copy-url'): void
  (e: 'copy-code'): void
}>()

const sourcesStore = useSourcesStore()
const settingsStore = useSettingsStore()

const cesiumEl = ref<HTMLDivElement | null>(null)
const creditEl = ref<HTMLDivElement | null>(null)

const loading = ref(true)
const errorMsg = ref<string | null>(null)
const exaggeration = ref(1.5)
const enableLighting = ref(true)
const wireframe = ref(false)
const imageryKey = ref<string>('live:google-satellite')

const hoverInfo = ref<{ lng: number; lat: number; height: number } | null>(null)

let CesiumMod: typeof CesiumTypes | null = null
let widget: CesiumTypes.CesiumWidget | null = null
let moveHandler: CesiumTypes.ScreenSpaceEventHandler | null = null
let disposed = false

// 1×1 柔和暖灰纯色 PNG（用于纯高程粘土光照模型，完全离线无网络请求）
const CLAY_DATA_URL =
  'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg=='

function isNonDemTileDataset(ds: DatasetInfo): boolean {
  if (ds.kind !== 'tiles' || ds.exists === false) return false
  const hay = `${ds.sourceId ?? ''} ${ds.title}`.toLowerCase()
  return !hay.includes('terrarium') && !hay.includes('高程')
}

function boundsOverlap(a: [number, number, number, number] | null, b: [number, number, number, number] | null): boolean {
  if (!a || !b) return true
  return a[0] < b[2] && a[2] > b[0] && a[1] < b[3] && a[3] > b[1]
}

const imageryOptions = computed(() => {
  const opts: { label: string; value: string }[] = []
  const offlineImgs = props.tileDatasets.filter(isNonDemTileDataset)
  for (const ds of offlineImgs) {
    opts.push({
      label: `离线影像 · ${ds.title}`,
      value: `ds:${ds.id}`,
    })
  }
  const preferredLive = ['google-satellite', 'google-terrain', 'esri-world-imagery']
  for (const sid of preferredLive) {
    const s = sourcesStore.findById(sid)
    if (s) {
      opts.push({
        label: `在线底图 · ${s.name}`,
        value: `live:${s.id}`,
      })
    }
  }
  opts.push({ label: '纯高程灰白模型（法线光照）', value: 'clay' })
  opts.push({ label: '内置离线地球底图 (NaturalEarth II)', value: 'natural-earth' })
  return opts
})

function isTransparentOverlayDataset(ds: DatasetInfo): boolean {
  const hay = `${ds.sourceId ?? ''} ${ds.title}`.toLowerCase()
  return (
    hay.includes('label') ||
    hay.includes('路网') ||
    hay.includes('注记') ||
    hay.includes('boundaries') ||
    hay.includes('cia') ||
    hay.includes('cva') ||
    hay.includes('cta')
  )
}

function pickDefaultImageryKey(): string {
  const candidates = props.tileDatasets.filter(
    (d) =>
      isNonDemTileDataset(d) &&
      !isTransparentOverlayDataset(d) &&
      boundsOverlap(d.bounds, props.terrain.bounds),
  )
  // 优先选择 WGS84 卫星影像离线集（与 WGS84 Cesium 地形零偏移贴合）
  const bestSatellite = candidates.find((d) => {
    const hay = `${d.sourceId ?? ''} ${d.title}`.toLowerCase()
    return d.datum !== 'GCJ02' && (hay.includes('satellite') || hay.includes('imagery') || hay.includes('影像'))
  })
  if (bestSatellite) return `ds:${bestSatellite.id}`
  if (candidates[0]) return `ds:${candidates[0].id}`
  if (sourcesStore.findById('google-satellite')) return 'live:google-satellite'
  return 'clay'
}

function setOptimalSolarTime(
  Cesium: typeof CesiumTypes,
  w: CesiumTypes.CesiumWidget,
  bounds: [number, number, number, number] | null,
): void {
  const midLon = bounds ? (bounds[0] + bounds[2]) / 2 : 116.4
  // 太阳位于目标区域东偏 35°（约当地上午 9:40，北半球夏至），呈现教科书级斜射山体阴影
  const rawUtcHour = 12.0 - (midLon + 35.0) / 15.0
  const utcHour = ((rawUtcHour % 24) + 24) % 24
  const h = Math.floor(utcHour)
  const m = Math.round((utcHour - h) * 60)
  w.clock.currentTime = Cesium.JulianDate.fromDate(new Date(Date.UTC(2026, 5, 21, h, m, 0)))
  w.clock.shouldAnimate = false
}

function flyToTerrain(oblique = true): void {
  if (!widget || !CesiumMod) return
  const Cesium = CesiumMod
  const b = props.terrain.bounds ?? [73.5, 18.0, 135.0, 53.5]
  const rect = Cesium.Rectangle.fromDegrees(
    Math.max(-180, b[0]),
    Math.max(-85, b[1]),
    Math.min(180, b[2]),
    Math.min(85, b[3]),
  )
  const sphere = Cesium.BoundingSphere.fromRectangle3D(rect, Cesium.Ellipsoid.WGS84, 600)
  const range = Math.max(sphere.radius * (oblique ? 2.25 : 2.6), 4_000)
  const pitch = Cesium.Math.toRadians(oblique ? -36 : -88)

  widget.camera.flyToBoundingSphere(sphere, {
    offset: new Cesium.HeadingPitchRange(0, pitch, range),
    duration: 0.9,
  })
}

function applyGlobeFlags(): void {
  if (!widget) return
  widget.scene.verticalExaggeration = exaggeration.value
  widget.scene.globe.enableLighting = enableLighting.value
  // Cesium 内部线框调试开关，用于直观检视 Martini RTIN 三角网
  const surface = (
    widget.scene.globe as unknown as {
      _surface?: { tileProvider?: { _debug?: { wireframe?: boolean } } }
    }
  )._surface
  if (surface?.tileProvider?._debug) {
    surface.tileProvider._debug.wireframe = wireframe.value
  }
}

async function applyImageryLayer(): Promise<void> {
  if (!widget || !CesiumMod) return
  const Cesium = CesiumMod
  const layers = widget.imageryLayers
  layers.removeAll(true)

  const key = imageryKey.value
  try {
    if (key === 'clay') {
      const clay = await Cesium.SingleTileImageryProvider.fromUrl(CLAY_DATA_URL)
      if (!widget || widget.isDestroyed()) return
      layers.addImageryProvider(clay)
      return
    }

    // 底层铺一层完全离线的 NaturalEarthII，避免局部区域外发黑
    const neProvider = await Cesium.TileMapServiceImageryProvider.fromUrl(
      Cesium.buildModuleUrl('Assets/Textures/NaturalEarthII'),
    )
    if (!widget || widget.isDestroyed()) return
    layers.addImageryProvider(neProvider)

    if (key === 'natural-earth') {
      return
    }

    if (key.startsWith('ds:')) {
      const dsId = key.slice(3)
      const ds = props.tileDatasets.find((d) => d.id === dsId)
      if (ds && props.httpBaseUrl) {
        const rect = ds.bounds
          ? Cesium.Rectangle.fromDegrees(
              Math.max(-180, ds.bounds[0]),
              Math.max(-85, ds.bounds[1]),
              Math.min(180, ds.bounds[2]),
              Math.min(85, ds.bounds[3]),
            )
          : undefined
        const provider = new Cesium.UrlTemplateImageryProvider({
          url: `${props.httpBaseUrl}/tiles/${ds.id}/{z}/{x}/{y}`,
          minimumLevel: ds.minZoom ?? 0,
          maximumLevel: ds.maxZoom ?? 18,
          rectangle: rect,
        })
        layers.addImageryProvider(provider)
      }
      return
    }

    if (key.startsWith('live:')) {
      const sid = key.slice(5)
      const s = sourcesStore.findById(sid)
      const provider = new Cesium.UrlTemplateImageryProvider({
        url: smkUrl(`/live/${sid}/{z}/{x}/{y}`),
        minimumLevel: s?.zoom[0] ?? 0,
        maximumLevel: s?.zoom[1] ?? 18,
      })
      layers.addImageryProvider(provider)
    }
  } catch (e) {
    notifyError(e)
  }
}

async function loadTerrainIntoViewer(): Promise<void> {
  if (!widget || !CesiumMod || !props.httpBaseUrl) return
  const Cesium = CesiumMod
  loading.value = true
  errorMsg.value = null
  try {
    const url = `${props.httpBaseUrl}/terrain/${props.terrain.id}/`
    const provider = await Cesium.CesiumTerrainProvider.fromUrl(url, {
      requestVertexNormals: true,
    })
    if (disposed || !widget || widget.isDestroyed()) return
    widget.terrainProvider = provider
    setOptimalSolarTime(Cesium, widget, props.terrain.bounds)
    applyGlobeFlags()
    flyToTerrain(true)
  } catch (e) {
    errorMsg.value = e instanceof Error ? e.message : String(e)
  } finally {
    loading.value = false
  }
}

async function initViewer(): Promise<void> {
  if (!cesiumEl.value || !creditEl.value) return
  loading.value = true
  errorMsg.value = null
  try {
    ;(globalThis as { CESIUM_BASE_URL?: string }).CESIUM_BASE_URL = '/cesium/'
    await import('@cesium/engine/Source/Widget/CesiumWidget.css')
    const Cesium = await import('@cesium/engine')
    if (disposed || !cesiumEl.value || !creditEl.value) return
    CesiumMod = Cesium

    // 使用无 Knockout 依赖的 CesiumWidget（严格兼容 Tauri 无 unsafe-eval 的 CSP 策略）
    const w = new Cesium.CesiumWidget(cesiumEl.value, {
      creditContainer: creditEl.value,
      skyBox: false,
      baseLayer: false,
      scene3DOnly: true,
    })
    if (w.scene.moon) {
      w.scene.moon.show = false
    }

    w.scene.backgroundColor = Cesium.Color.fromCssColorString(
      settingsStore.isDark ? '#0b1020' : '#dce6f2',
    )
    w.scene.globe.depthTestAgainstTerrain = true
    w.scene.globe.baseColor = Cesium.Color.fromCssColorString('#cfd8e3')

    // 鼠标悬停实时读取 3D 地形表面经纬度与海拔高度
    moveHandler = new Cesium.ScreenSpaceEventHandler(w.scene.canvas)
    moveHandler.setInputAction((movement: CesiumTypes.ScreenSpaceEventHandler.MotionEvent) => {
      if (!widget || widget.isDestroyed()) return
      const ray = widget.camera.getPickRay(movement.endPosition)
      if (!ray) {
        hoverInfo.value = null
        return
      }
      const hit = widget.scene.globe.pick(ray, widget.scene)
      if (!hit) {
        hoverInfo.value = null
        return
      }
      const carto = Cesium.Cartographic.fromCartesian(hit)
      const h = carto.height / Math.max(exaggeration.value, 0.01)
      hoverInfo.value = {
        lng: Cesium.Math.toDegrees(carto.longitude),
        lat: Cesium.Math.toDegrees(carto.latitude),
        height: h,
      }
    }, Cesium.ScreenSpaceEventType.MOUSE_MOVE)

    widget = w
    imageryKey.value = pickDefaultImageryKey()
    await applyImageryLayer()
    await loadTerrainIntoViewer()
  } catch (e) {
    errorMsg.value = e instanceof Error ? e.message : String(e)
    loading.value = false
  }
}

watch([exaggeration, enableLighting, wireframe], () => {
  applyGlobeFlags()
})

watch(imageryKey, () => {
  if (widget && !widget.isDestroyed()) {
    void applyImageryLayer()
  }
})

watch(
  () => [props.terrain.id, props.httpBaseUrl] as const,
  () => {
    if (widget && !widget.isDestroyed()) {
      imageryKey.value = pickDefaultImageryKey()
      void applyImageryLayer()
      void loadTerrainIntoViewer()
    }
  },
)

watch(
  () => settingsStore.isDark,
  (dark) => {
    if (widget && !widget.isDestroyed() && CesiumMod) {
      widget.scene.backgroundColor = CesiumMod.Color.fromCssColorString(
        dark ? '#0b1020' : '#dce6f2',
      )
    }
  },
)

onMounted(() => {
  void initViewer()
})

onBeforeUnmount(() => {
  disposed = true
  moveHandler?.destroy()
  moveHandler = null
  if (widget && !widget.isDestroyed()) {
    widget.destroy()
  }
  widget = null
})
</script>

<template>
  <div style="display: flex; flex-direction: column; height: 100%; min-height: 0; overflow: hidden">
    <!-- 顶部 3D 地形控制条 -->
    <div class="smk-cesium-header">
      <div style="display: flex; align-items: center; justify-content: space-between; gap: 10px">
        <div style="display: flex; align-items: center; gap: 8px; min-width: 0">
          <NTag size="tiny" :bordered="false" type="info" class="smk-nowrap">Cesium 3D</NTag>
          <NText strong style="overflow: hidden; text-overflow: ellipsis; white-space: nowrap">
            {{ terrain.title }}
          </NText>
        </div>

        <NSpace align="center" :wrap="false" :size="6">
          <NButton size="tiny" secondary class="smk-nowrap" @click="flyToTerrain(true)">
            3D 斜视
          </NButton>
          <NButton size="tiny" secondary class="smk-nowrap" @click="flyToTerrain(false)">
            俯视
          </NButton>
          <NButton size="tiny" type="info" secondary class="smk-nowrap" @click="emit('copy-code')">
            <template #icon><SmkIcon name="copy" :size="12" /></template>
            复制代码
          </NButton>
          <NButton size="tiny" quaternary class="smk-nowrap" @click="emit('close')">
            返回 2D
          </NButton>
        </NSpace>
      </div>

      <!-- 影像贴图、高程夸张、光照与 RTIN 线框控制条 -->
      <div class="smk-cesium-controls">
        <div style="display: flex; align-items: center; gap: 6px; flex: 1; min-width: 170px">
          <span style="font-size: 11px; color: var(--smk-text-3); white-space: nowrap">贴图</span>
          <NSelect
            v-model:value="imageryKey"
            size="tiny"
            :options="imageryOptions"
            style="flex: 1; min-width: 140px"
          />
        </div>

        <div style="display: flex; align-items: center; gap: 6px">
          <span style="font-size: 11px; color: var(--smk-text-3); white-space: nowrap">夸张</span>
          <NSlider
            v-model:value="exaggeration"
            :min="1"
            :max="4"
            :step="0.5"
            :tooltip="false"
            style="width: 66px"
          />
          <span class="smk-mono" style="font-size: 11px; color: var(--smk-text-2); width: 28px">
            {{ exaggeration.toFixed(1) }}×
          </span>
        </div>

        <div style="display: inline-flex; align-items: center; gap: 5px">
          <NSwitch v-model:value="enableLighting" size="small" />
          <span style="font-size: 11px; color: var(--smk-text-2); white-space: nowrap">光照</span>
        </div>

        <div style="display: inline-flex; align-items: center; gap: 5px">
          <NSwitch v-model:value="wireframe" size="small" />
          <span style="font-size: 11px; color: var(--smk-text-2); white-space: nowrap">线框</span>
        </div>
      </div>
    </div>

    <!-- Cesium WebGL 画布容器 -->
    <div style="position: relative; flex: 1; min-height: 0; overflow: hidden">
      <div ref="cesiumEl" style="position: absolute; inset: 0" />
      <div ref="creditEl" style="display: none" />

      <!-- 加载指示 -->
      <div
        v-if="loading"
        style="
          position: absolute;
          inset: 0;
          display: flex;
          flex-direction: column;
          align-items: center;
          justify-content: center;
          gap: 10px;
          background: rgba(248, 249, 251, 0.72);
          backdrop-filter: blur(4px);
          z-index: 10;
        "
      >
        <NSpin size="medium" />
        <NText depth="2" style="font-size: 12px">正在加载 CesiumJS 3D 地形引擎…</NText>
      </div>

      <!-- 错误提示 -->
      <div
        v-if="errorMsg"
        class="smk-hud-card"
        style="
          position: absolute;
          top: 14px;
          left: 14px;
          right: 14px;
          padding: 10px 12px;
          z-index: 12;
          border-color: rgba(220, 38, 38, 0.35);
        "
      >
        <div style="font-size: 12px; font-weight: 600; color: var(--smk-crimson); margin-bottom: 2px">
          Cesium 地形加载失败
        </div>
        <div class="smk-mono" style="font-size: 11px; color: var(--smk-text-2); word-break: break-all">
          {{ errorMsg }}
        </div>
      </div>

      <!-- 左下角操作提示胶囊 -->
      <div
        class="smk-hud-pill"
        style="
          position: absolute;
          bottom: 12px;
          left: 12px;
          z-index: 6;
          padding: 4px 10px;
          font-size: 11px;
          color: var(--smk-text-2);
        "
      >
        左键拖拽平移 · 滚轮缩放 · 中键或 Ctrl+左键旋转俯仰
      </div>

      <!-- 右下角实时 3D 坐标与海拔读数胶囊 -->
      <div
        v-if="hoverInfo"
        class="smk-hud-pill smk-mono"
        style="
          position: absolute;
          bottom: 12px;
          right: 12px;
          z-index: 6;
          padding: 4px 10px;
          font-size: 11px;
          display: inline-flex;
          align-items: center;
          gap: 8px;
        "
      >
        <span>{{ hoverInfo.lng.toFixed(5) }}, {{ hoverInfo.lat.toFixed(5) }}</span>
        <span style="color: var(--smk-accent); font-weight: 700">
          H {{ Math.round(hoverInfo.height) }} m
        </span>
      </div>
    </div>
  </div>
</template>

<style scoped>
.smk-cesium-header {
  padding: 10px 14px;
  border-bottom: 1px solid var(--smk-border);
  display: flex;
  flex-direction: column;
  gap: 8px;
  flex-shrink: 0;
  background: var(--smk-surface);
}

.smk-cesium-controls {
  display: flex;
  align-items: center;
  gap: 10px;
  flex-wrap: wrap;
  padding: 6px 9px;
  border-radius: 7px;
  background: var(--smk-surface-2);
  border: 1px solid var(--smk-border);
}
</style>
