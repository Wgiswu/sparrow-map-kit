<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import {
  NAlert,
  NButton,
  NInput,
  NInputNumber,
  NModal,
  NSelect,
  NSlider,
  NSpace,
  NSwitch,
  NTag,
  NText,
} from 'naive-ui'
import { open as openDialog, save as saveDialog } from '@tauri-apps/plugin-dialog'
import { useDebounceFn } from '@vueuse/core'
import {
  checkMosaicExport,
  checkTerrainExport,
  createMosaicExport,
  createTerrainExport,
  getDatasetTileZooms,
} from '@/api/tasks'
import { isTauriRuntime } from '@/api/invoke'
import { notifyError, notifySuccess } from '@/api/error'
import { useTaskStore } from '@/stores/tasks'
import type {
  DatasetInfo,
  DemEncoding,
  ExportCheck,
  GcjCorrection,
  MosaicExportSpec,
  MosaicFormat,
  TerrainExportCheck,
  TerrainExportSpec,
} from '@/api/types'
import { formatBytes, formatCount } from '@/utils/format'
import SmkIcon from '@/components/common/SmkIcon.vue'

type ExportCategory = 'imagery' | 'dem'
type DemTargetMode = 'cesiumTerrain' | 'demCog' | 'demGeoTiff'

const props = defineProps<{
  show: boolean
  dataset: DatasetInfo | null
}>()

const emit = defineEmits<{
  (e: 'update:show', v: boolean): void
  (e: 'created', taskId: string): void
}>()

const router = useRouter()
const taskStore = useTaskStore()

const loadingZooms = ref(false)
const availableZooms = ref<number[]>([])
const hasEmbeddedArea = ref(false)

// 顶层模式：影像拼接 vs DEM 高程 / Cesium 3D 地形
const category = ref<ExportCategory>('imagery')
const imageryFormat = ref<'cog' | 'geoTiff' | 'png' | 'jpeg'>('cog')
const demMode = ref<DemTargetMode>('cesiumTerrain')

// 通用 & 栅格拼接参数
const selectedZoom = ref<number | null>(null)
const jpegQuality = ref(88)
const clipToArea = ref(false)
const gcjMode = ref<'none' | GcjCorrection>('none')
const outputPath = ref('')

// DEM & Cesium 地形专属参数
const demEncoding = ref<DemEncoding>('terrarium')
const terrainMaxZoom = ref<number>(12)
const terrainMaxErrorM = ref<number>(2.0)
const terrainIncludeNormals = ref(true)
const terrainRegisterDataset = ref(true)
const terrainOutputDir = ref('')

const checking = ref(false)
const mosaicCheck = ref<ExportCheck | null>(null)
const terrainCheck = ref<TerrainExportCheck | null>(null)
const checkError = ref<string | null>(null)
const submitting = ref(false)

const isGcjDataset = computed(() => props.dataset?.datum === 'GCJ02')
const isTerrainMode = computed(
  () => category.value === 'dem' && demMode.value === 'cesiumTerrain',
)
const activeMosaicFormat = computed<MosaicFormat>(() => {
  if (category.value === 'imagery') return imageryFormat.value
  return demMode.value === 'demGeoTiff' ? 'demGeoTiff' : 'demCog'
})

function detectElevationDataset(ds: DatasetInfo): boolean {
  const hay = `${ds.sourceId ?? ''} ${ds.title}`.toLowerCase()
  return (
    hay.includes('terrarium') ||
    hay.includes('dem') ||
    hay.includes('高程') ||
    hay.includes('elevation')
  )
}

const IMAGERY_META: Record<
  'cog' | 'geoTiff' | 'png' | 'jpeg',
  { label: string; ext: string; filterName: string; hint: string }
> = {
  cog: {
    label: 'GeoTIFF / COG',
    ext: 'tif',
    filterName: 'Cloud Optimized GeoTIFF',
    hint: '256×256 分块 + 自动金字塔 + EPSG:3857，QGIS / ArcGIS 秒开缩放，支持流式低内存与 BigTIFF。',
  },
  geoTiff: {
    label: 'GeoTIFF',
    ext: 'tif',
    filterName: 'GeoTIFF',
    hint: '256×256 分块 Deflate 无损压缩 + EPSG:3857 坐标系（不含金字塔，生成更快、体积略小）。',
  },
  png: {
    label: 'PNG',
    ext: 'png',
    filterName: 'PNG 图像',
    hint: '无损流式 PNG，保留透明通道，自动附带 .pgw 世界文件与 .prj 坐标系文件。',
  },
  jpeg: {
    label: 'JPEG',
    ext: 'jpg',
    filterName: 'JPEG 图像',
    hint: '高压缩比有损图像（白色背景），自动附带 .jgw 与 .prj；单边上限 65,535 px。',
  },
}

const DEM_META: Record<DemTargetMode, { label: string; hint: string }> = {
  cesiumTerrain: {
    label: 'Cesium 地形 (.terrain)',
    hint: '纯 Rust 生成标准 Quantized-Mesh 1.0 目录（layer.json + {z}/{x}/{y}.terrain + 八面体法线），自动补齐 z0 根节点，CesiumJS 零插件离线直连。',
  },
  demCog: {
    label: 'DEM COG (Float32)',
    hint: '解码为单波段 Float32 真实海拔（米）+ 256×256 分块 + 金字塔 + GDAL_NODATA=-9999 + EPSG:3857，QGIS / Blender / ArcGIS 直接做坡度与三维分析。',
  },
  demGeoTiff: {
    label: 'DEM GeoTIFF (Float32)',
    hint: '解码为单波段 Float32 真实海拔（米）分块 GeoTIFF（无金字塔），适合外部脚本、GDAL 或 Blender 快速读取。',
  },
}

const zoomOptions = computed(() =>
  availableZooms.value.map((z) => ({
    label: `z${z}`,
    value: z,
  })),
)

const terrainZoomOptions = computed(() => {
  const maxSrc = availableZooms.value[availableZooms.value.length - 1] ?? 14
  const upper = Math.min(18, Math.max(maxSrc, 12))
  const opts: { label: string; value: number }[] = []
  for (let z = 1; z <= upper; z += 1) {
    const tag = z === Math.max(1, maxSrc - 1) ? '（推荐匹配源精度）' : ''
    opts.push({ label: `z0 – z${z}${tag}`, value: z })
  }
  return opts
})

function sanitizeFilename(name: string): string {
  return name.replace(/[<>:"/\\|?*]+/g, '_').replace(/\s+/g, ' ').trim() || 'mosaic'
}

function defaultFilename(): string {
  const title = sanitizeFilename(props.dataset?.title ?? 'mosaic')
  const z = selectedZoom.value ?? props.dataset?.maxZoom ?? 12
  if (category.value === 'dem') {
    return `${title}-DEM-Float32-z${z}.tif`
  }
  const suffix = gcjMode.value !== 'none' ? '-WGS84' : ''
  const ext = IMAGERY_META[imageryFormat.value].ext
  return `${title}-z${z}${suffix}.${ext}`
}

function replaceExtIfPresent(path: string, nextExt: string): string {
  if (!path) return path
  const m = path.match(/^(.*)\.(tif|tiff|png|jpg|jpeg)$/i)
  if (m && m[1]) {
    return `${m[1]}.${nextExt}`
  }
  return path
}

function buildMosaicSpec(): MosaicExportSpec | null {
  if (!props.dataset || selectedZoom.value === null) return null
  const isDem = category.value === 'dem'
  return {
    datasetId: props.dataset.id,
    zoom: selectedZoom.value,
    format: activeMosaicFormat.value,
    jpegQuality: jpegQuality.value,
    demEncoding: isDem ? demEncoding.value : null,
    clipToArea: hasEmbeddedArea.value && clipToArea.value,
    clipArea: null,
    background: null,
    correctGcj: !isDem && isGcjDataset.value && gcjMode.value !== 'none' ? gcjMode.value : null,
    outputPath: outputPath.value.trim(),
  }
}

function buildTerrainSpec(): TerrainExportSpec | null {
  if (!props.dataset) return null
  return {
    datasetId: props.dataset.id,
    maxZoom: terrainMaxZoom.value,
    demEncoding: demEncoding.value,
    maxErrorM: terrainMaxErrorM.value,
    includeNormals: terrainIncludeNormals.value,
    outputDir: terrainOutputDir.value.trim(),
    title: null,
    registerDataset: terrainRegisterDataset.value,
  }
}

const runCheck = useDebounceFn(async () => {
  if (!props.dataset || !isTauriRuntime()) return
  checking.value = true
  checkError.value = null
  try {
    if (isTerrainMode.value) {
      const spec = buildTerrainSpec()
      if (!spec) return
      mosaicCheck.value = null
      terrainCheck.value = await checkTerrainExport(spec)
    } else {
      const spec = buildMosaicSpec()
      if (!spec) return
      terrainCheck.value = null
      mosaicCheck.value = await checkMosaicExport(spec)
    }
  } catch (e) {
    mosaicCheck.value = null
    terrainCheck.value = null
    if (e && typeof e === 'object' && 'message' in e) {
      checkError.value = String((e as { message: unknown }).message)
    } else {
      checkError.value = String(e)
    }
  } finally {
    checking.value = false
  }
}, 200)

async function initForDataset(ds: DatasetInfo): Promise<void> {
  availableZooms.value = []
  hasEmbeddedArea.value = false
  selectedZoom.value = null
  const isElev = detectElevationDataset(ds)
  category.value = isElev ? 'dem' : 'imagery'
  imageryFormat.value = 'cog'
  demMode.value = 'cesiumTerrain'
  demEncoding.value = 'terrarium'
  jpegQuality.value = 88
  clipToArea.value = false
  gcjMode.value = ds.datum === 'GCJ02' ? 'perPixel' : 'none'
  outputPath.value = ''
  terrainOutputDir.value = ''
  terrainMaxErrorM.value = 2.0
  terrainIncludeNormals.value = true
  terrainRegisterDataset.value = true
  mosaicCheck.value = null
  terrainCheck.value = null
  checkError.value = null

  if (!isTauriRuntime()) {
    const zMin = ds.minZoom ?? 10
    const zMax = ds.maxZoom ?? zMin
    const zs: number[] = []
    for (let z = zMin; z <= zMax; z += 1) zs.push(z)
    availableZooms.value = zs
    selectedZoom.value = zs[zs.length - 1] ?? null
    terrainMaxZoom.value = Math.max(1, Math.min(13, zMax - 1))
    return
  }

  loadingZooms.value = true
  try {
    const info = await getDatasetTileZooms(ds.id)
    availableZooms.value = info.zooms
    hasEmbeddedArea.value = info.hasEmbeddedArea
    clipToArea.value = info.hasEmbeddedArea
    const maxAvail = info.zooms[info.zooms.length - 1] ?? 12
    const preferred = [...info.zooms].reverse().find((z) => z <= 15) ?? maxAvail
    selectedZoom.value = preferred
    terrainMaxZoom.value = Math.max(1, Math.min(13, maxAvail > 1 ? maxAvail - 1 : maxAvail))
    void runCheck()
  } catch (e) {
    notifyError(e)
  } finally {
    loadingZooms.value = false
  }
}

watch(
  () => [props.show, props.dataset?.id] as const,
  ([show]) => {
    if (show && props.dataset) {
      void initForDataset(props.dataset)
    }
  },
)

watch([category, imageryFormat, demMode], () => {
  if (!isTerrainMode.value && outputPath.value) {
    const ext =
      category.value === 'dem' ? 'tif' : IMAGERY_META[imageryFormat.value].ext
    outputPath.value = replaceExtIfPresent(outputPath.value, ext)
  }
  if (props.show && props.dataset) {
    void runCheck()
  }
})

watch(
  [
    selectedZoom,
    clipToArea,
    gcjMode,
    jpegQuality,
    demEncoding,
    terrainMaxZoom,
    terrainMaxErrorM,
    terrainIncludeNormals,
  ],
  () => {
    if (props.show && props.dataset) {
      void runCheck()
    }
  },
)

async function pickOutputPath(): Promise<void> {
  try {
    if (isTerrainMode.value) {
      const chosen = await openDialog({
        title: '选择 Cesium 3D 地形输出目录（将自动创建子目录保存 layer.json 与 .terrain）',
        directory: true,
        multiple: false,
      })
      if (typeof chosen === 'string' && chosen) {
        const sub = `${sanitizeFilename(props.dataset?.title ?? 'cesium')}-terrain-z${terrainMaxZoom.value}`
        const sep = chosen.includes('\\') ? '\\' : '/'
        const cleanBase = chosen.replace(/[\\/]+$/, '')
        terrainOutputDir.value = `${cleanBase}${sep}${sub}`
      }
      return
    }
    const isDem = category.value === 'dem'
    const filterName = isDem ? 'Float32 DEM GeoTIFF' : IMAGERY_META[imageryFormat.value].filterName
    const ext = isDem ? 'tif' : IMAGERY_META[imageryFormat.value].ext
    const chosen = await saveDialog({
      title: isDem ? '选择 Float32 DEM GeoTIFF 保存位置' : '选择拼接导出文件保存位置',
      defaultPath: outputPath.value || defaultFilename(),
      filters: [{ name: filterName, extensions: [ext] }],
    })
    if (typeof chosen === 'string' && chosen) {
      outputPath.value = chosen
    }
  } catch (e) {
    notifyError(e)
  }
}

const canSubmit = computed(() => {
  if (!props.dataset || checking.value || checkError.value || submitting.value) return false
  if (isTerrainMode.value) {
    return terrainOutputDir.value.trim().length > 0
  }
  return selectedZoom.value !== null && outputPath.value.trim().length > 0
})

async function submitExport(): Promise<void> {
  if (!canSubmit.value) return
  submitting.value = true
  try {
    if (isTerrainMode.value) {
      const spec = buildTerrainSpec()
      if (!spec || !spec.outputDir) return
      const summary = await createTerrainExport(spec, true)
      await taskStore.refresh()
      notifySuccess(`已创建 Cesium 3D 地形导出任务：${summary.name}`)
      emit('created', summary.id)
      emit('update:show', false)
      void router.push('/tasks')
    } else {
      const spec = buildMosaicSpec()
      if (!spec || !spec.outputPath) return
      const summary = await createMosaicExport(spec, true)
      await taskStore.refresh()
      notifySuccess(`已创建拼接导出任务：${summary.name}`)
      emit('created', summary.id)
      emit('update:show', false)
      void router.push('/tasks')
    }
  } catch (e) {
    notifyError(e)
  } finally {
    submitting.value = false
  }
}
</script>

<template>
  <NModal
    :show="show"
    preset="card"
    style="width: 590px; max-width: calc(100vw - 32px)"
    :bordered="true"
    @update:show="(v: boolean) => emit('update:show', v)"
  >
    <template #header>
      <div style="display: flex; align-items: center; gap: 8px">
        <SmkIcon name="image" :size="16" style="color: var(--smk-accent)" />
        <span>离线数据导出（影像拼接 / Float32 DEM / Cesium 地形）</span>
      </div>
    </template>

    <div v-if="dataset" style="display: flex; flex-direction: column; gap: 13px">
      <!-- 数据集摘要条 -->
      <div class="smk-exp-summary">
        <div style="min-width: 0">
          <div
            style="
              font-size: 13px;
              font-weight: 600;
              color: var(--smk-text);
              overflow: hidden;
              text-overflow: ellipsis;
              white-space: nowrap;
            "
            :title="dataset.title"
          >
            {{ dataset.title }}
          </div>
          <div class="smk-mono" style="font-size: 11px; color: var(--smk-text-3); margin-top: 2px">
            基准 {{ dataset.datum ?? 'WGS84' }} · 已有级别
            {{
              availableZooms.length
                ? `z${availableZooms[0]}–z${availableZooms[availableZooms.length - 1]}`
                : '探测中…'
            }}
            · {{ formatBytes(dataset.bytes) }}
          </div>
        </div>
        <NTag
          size="small"
          :bordered="false"
          :type="detectElevationDataset(dataset) ? 'info' : isGcjDataset ? 'warning' : 'success'"
          class="smk-nowrap"
        >
          {{
            detectElevationDataset(dataset)
              ? '高程 DEM 源'
              : isGcjDataset
                ? 'GCJ-02（可纠偏至 WGS84）'
                : 'WGS84 标准基准'
          }}
        </NTag>
      </div>

      <!-- 顶层导出模式切换：影像拼接 vs DEM / Cesium 3D 地形 -->
      <div
        class="smk-seg-track"
        style="grid-template-columns: repeat(2, 1fr); border: 1px solid var(--smk-border)"
      >
        <button
          type="button"
          class="smk-seg-btn"
          :class="{ 'is-active': category === 'imagery' }"
          @click="category = 'imagery'"
        >
          影像 / 地图大图拼接（COG / PNG / JPG）
        </button>
        <button
          type="button"
          class="smk-seg-btn"
          :class="{ 'is-active': category === 'dem' }"
          @click="category = 'dem'"
        >
          DEM 高程导出（Cesium .terrain / Float32 COG）
        </button>
      </div>

      <!-- ════════════ 模式 A：常规影像拼接 ════════════ -->
      <template v-if="category === 'imagery'">
        <div style="display: grid; grid-template-columns: 118px 1fr; gap: 12px; align-items: end">
          <div>
            <div class="smk-exp-label">导出级别</div>
            <NSelect
              v-model:value="selectedZoom"
              size="small"
              :loading="loadingZooms"
              :options="zoomOptions"
              placeholder="选择级别"
            />
          </div>
          <div>
            <div class="smk-exp-label">输出格式</div>
            <div
              class="smk-seg-track"
              style="grid-template-columns: repeat(4, 1fr); border: 1px solid var(--smk-border)"
            >
              <button
                v-for="fmt in (['cog', 'geoTiff', 'png', 'jpeg'] as const)"
                :key="fmt"
                type="button"
                class="smk-seg-btn"
                :class="{ 'is-active': imageryFormat === fmt }"
                @click="imageryFormat = fmt"
              >
                {{ IMAGERY_META[fmt].label }}
              </button>
            </div>
          </div>
        </div>

        <div class="smk-exp-hint">{{ IMAGERY_META[imageryFormat].hint }}</div>

        <div v-if="imageryFormat === 'jpeg'" class="smk-exp-row">
          <span class="smk-exp-label" style="margin: 0">JPEG 压缩质量</span>
          <div style="display: flex; align-items: center; gap: 10px; flex: 1; max-width: 260px">
            <NSlider
              v-model:value="jpegQuality"
              :min="60"
              :max="100"
              :step="2"
              :tooltip="false"
              style="flex: 1"
            />
            <span class="smk-mono" style="font-size: 12px; width: 36px; text-align: right">
              {{ jpegQuality }}%
            </span>
          </div>
        </div>

        <div v-if="isGcjDataset" class="smk-exp-box">
          <div style="font-size: 12.5px; font-weight: 600; color: var(--smk-text); margin-bottom: 2px">
            GCJ-02 → WGS84 坐标纠偏重采样
          </div>
          <div style="font-size: 11px; color: var(--smk-text-3); margin-bottom: 8px">
            将高德/腾讯火星偏移瓦片重采样到标准 EPSG:3857 (WGS84) 网格，可直接与矢量/无人机影像套合
          </div>
          <div
            class="smk-seg-track"
            style="grid-template-columns: repeat(3, 1fr); border: 1px solid var(--smk-border)"
          >
            <button
              type="button"
              class="smk-seg-btn"
              :class="{ 'is-active': gcjMode === 'none' }"
              @click="gcjMode = 'none'"
            >
              不纠偏
            </button>
            <button
              type="button"
              class="smk-seg-btn"
              :class="{ 'is-active': gcjMode === 'perTileShift' }"
              @click="gcjMode = 'perTileShift'"
            >
              逐瓦片平移（≤1px）
            </button>
            <button
              type="button"
              class="smk-seg-btn"
              :class="{ 'is-active': gcjMode === 'perPixel' }"
              @click="gcjMode = 'perPixel'"
            >
              逐像素重采样（≤0.5px）
            </button>
          </div>
        </div>
      </template>

      <!-- ════════════ 模式 B：DEM 高程 & Cesium 3D 地形 ════════════ -->
      <template v-else>
        <div>
          <div class="smk-exp-label">高程导出目标格式</div>
          <div
            class="smk-seg-track"
            style="grid-template-columns: repeat(3, 1fr); border: 1px solid var(--smk-border)"
          >
            <button
              v-for="m in (['cesiumTerrain', 'demCog', 'demGeoTiff'] as DemTargetMode[])"
              :key="m"
              type="button"
              class="smk-seg-btn"
              :class="{ 'is-active': demMode === m }"
              @click="demMode = m"
            >
              {{ DEM_META[m].label }}
            </button>
          </div>
        </div>

        <div class="smk-exp-hint">{{ DEM_META[demMode].hint }}</div>

        <div style="display: grid; grid-template-columns: 1fr 1fr; gap: 12px">
          <div>
            <div class="smk-exp-label">
              {{ isTerrainMode ? '地形金字塔范围（自动补齐 z0）' : '导出级别' }}
            </div>
            <NSelect
              v-if="isTerrainMode"
              v-model:value="terrainMaxZoom"
              size="small"
              :loading="loadingZooms"
              :options="terrainZoomOptions"
            />
            <NSelect
              v-else
              v-model:value="selectedZoom"
              size="small"
              :loading="loadingZooms"
              :options="zoomOptions"
              placeholder="选择级别"
            />
          </div>
          <div>
            <div class="smk-exp-label">源高程 RGB 编码</div>
            <NSelect
              v-model:value="demEncoding"
              size="small"
              :options="[
                { label: 'AWS / Mapzen Terrarium（默认）', value: 'terrarium' },
                { label: 'Mapbox Terrain-RGB', value: 'mapboxRgb' },
              ]"
            />
          </div>
        </div>

        <!-- Cesium Quantized-Mesh 专属控制 -->
        <template v-if="isTerrainMode">
          <div class="smk-exp-box" style="display: flex; flex-direction: column; gap: 9px">
            <div style="display: flex; align-items: center; justify-content: space-between; gap: 10px">
              <div>
                <div style="font-size: 12px; font-weight: 600; color: var(--smk-text)">
                  RTIN 网格简化误差容限（米）
                </div>
                <div style="font-size: 11px; color: var(--smk-text-3)">
                  误差越小山地越精细、文件越大；平地自动压缩为极简三角网
                </div>
              </div>
              <NSpace align="center" :size="6" :wrap="false">
                <NInputNumber
                  v-model:value="terrainMaxErrorM"
                  size="tiny"
                  :min="0.5"
                  :max="50"
                  :step="0.5"
                  style="width: 82px"
                />
                <NButton
                  v-for="preset in [
                    { v: 1.0, label: '1m' },
                    { v: 2.0, label: '2m' },
                    { v: 5.0, label: '5m' },
                  ]"
                  :key="preset.v"
                  size="tiny"
                  :type="terrainMaxErrorM === preset.v ? 'primary' : 'default'"
                  :secondary="terrainMaxErrorM !== preset.v"
                  @click="terrainMaxErrorM = preset.v"
                >
                  {{ preset.label }}
                </NButton>
              </NSpace>
            </div>

            <div style="display: flex; align-items: center; justify-content: space-between; gap: 10px">
              <span style="font-size: 12px; color: var(--smk-text-2)">
                写入八面体顶点法线（Cesium 实时太阳光照与地形阴影）
              </span>
              <NSwitch v-model:value="terrainIncludeNormals" size="small" />
            </div>

            <div style="display: flex; align-items: center; justify-content: space-between; gap: 10px">
              <span style="font-size: 12px; color: var(--smk-text-2)">
                导出后自动纳管入库，并在本地 HTTP 服务中发布供 CesiumJS 加载
              </span>
              <NSwitch v-model:value="terrainRegisterDataset" size="small" />
            </div>
          </div>
        </template>
      </template>

      <!-- 多边形精确裁剪（仅栅格导出模式） -->
      <div v-if="!isTerrainMode && hasEmbeddedArea" class="smk-exp-row">
        <div>
          <div style="font-size: 12.5px; font-weight: 500; color: var(--smk-text)">
            按下载边界多边形精确裁剪
          </div>
          <div style="font-size: 11px; color: var(--smk-text-3)">
            {{
              category === 'dem'
                ? '边界外自动写入 GDAL_NODATA (-9999)，QGIS 中透明无黑边'
                : '边界外像素自动置为透明（JPEG 为纯白）'
            }}
          </div>
        </div>
        <NSwitch v-model:value="clipToArea" size="small" />
      </div>

      <!-- 保存路径 / 输出目录 -->
      <div>
        <div class="smk-exp-label">
          {{ isTerrainMode ? '输出目录（写入 layer.json 与 {z}/{x}/{y}.terrain）' : '保存路径' }}
        </div>
        <div style="display: flex; gap: 8px">
          <NInput
            v-if="isTerrainMode"
            v-model:value="terrainOutputDir"
            size="small"
            placeholder="点击右侧选择导出目录…"
          />
          <NInput
            v-else
            v-model:value="outputPath"
            size="small"
            placeholder="点击右侧「浏览保存位置」选择导出文件…"
            readonly
          />
          <NButton size="small" secondary class="smk-nowrap" @click="pickOutputPath">
            <template #icon><SmkIcon name="folder" :size="14" /></template>
            {{ isTerrainMode ? '选择输出目录' : '浏览保存位置' }}
          </NButton>
        </div>
      </div>

      <!-- 实时预检 KPI（Cesium 地形） -->
      <div v-if="isTerrainMode && terrainCheck" class="smk-exp-kpi-grid">
        <div class="smk-exp-kpi">
          <span class="smk-exp-kpi-label">地形级别范围</span>
          <span class="smk-exp-kpi-val smk-mono">
            z{{ terrainCheck.minZoom }} – z{{ terrainCheck.maxZoom }}
          </span>
          <span class="smk-exp-kpi-sub">EPSG:4326 TMS · 含根瓦片</span>
        </div>
        <div class="smk-exp-kpi">
          <span class="smk-exp-kpi-label">生成 .terrain 瓦片</span>
          <span class="smk-exp-kpi-val smk-mono">{{ formatCount(terrainCheck.totalTiles) }}</span>
          <span class="smk-exp-kpi-sub">
            {{ terrainIncludeNormals ? 'Quantized-Mesh + 法线' : 'Quantized-Mesh 1.0' }}
          </span>
        </div>
        <div class="smk-exp-kpi">
          <span class="smk-exp-kpi-label">预估总体积</span>
          <span class="smk-exp-kpi-val smk-mono">{{ formatBytes(terrainCheck.estOutputBytes) }}</span>
          <span class="smk-exp-kpi-sub">gzip 压缩 + layer.json</span>
        </div>
      </div>

      <!-- 实时预检 KPI（影像 / Float32 DEM GeoTIFF） -->
      <div v-else-if="!isTerrainMode && mosaicCheck" class="smk-exp-kpi-grid">
        <div class="smk-exp-kpi">
          <span class="smk-exp-kpi-label">输出像素尺寸</span>
          <span class="smk-exp-kpi-val smk-mono">
            {{ formatCount(mosaicCheck.widthPx) }} × {{ formatCount(mosaicCheck.heightPx) }}
          </span>
          <span class="smk-exp-kpi-sub smk-mono">
            {{ mosaicCheck.tileCols }} × {{ mosaicCheck.tileRows }} 瓦片（{{
              formatCount(mosaicCheck.totalTiles)
            }}）
          </span>
        </div>
        <div class="smk-exp-kpi">
          <span class="smk-exp-kpi-label">预估文件体积</span>
          <span class="smk-exp-kpi-val smk-mono">{{ formatBytes(mosaicCheck.estOutputBytes) }}</span>
          <span class="smk-exp-kpi-sub">
            {{
              activeMosaicFormat === 'demCog'
                ? 'Float32 + 金字塔 + NoData'
                : activeMosaicFormat === 'demGeoTiff'
                  ? 'Float32 单波段米制'
                  : activeMosaicFormat === 'cog'
                    ? '含自动金字塔'
                    : activeMosaicFormat === 'png' || activeMosaicFormat === 'jpeg'
                      ? '含 .pgw/.prj'
                      : 'Deflate 压缩'
            }}
          </span>
        </div>
        <div class="smk-exp-kpi">
          <span class="smk-exp-kpi-label">预估峰值内存</span>
          <span class="smk-exp-kpi-val smk-mono">{{ formatBytes(mosaicCheck.estMemoryBytes) }}</span>
          <span class="smk-exp-kpi-sub">流式读带低内存</span>
        </div>
      </div>

      <NAlert v-if="checkError" type="error" :bordered="false" size="small">
        {{ checkError }}
      </NAlert>

      <NAlert
        v-for="(w, idx) in (isTerrainMode ? terrainCheck?.warnings : mosaicCheck?.warnings) ?? []"
        :key="idx"
        type="warning"
        :bordered="false"
        size="small"
      >
        {{ w }}
      </NAlert>
    </div>

    <template #footer>
      <div style="display: flex; align-items: center; justify-content: space-between; gap: 10px">
        <NText depth="3" style="font-size: 11.5px">
          导出任务将在后台「任务中心」多线程执行，完成后可一键查看
        </NText>
        <NSpace :size="8">
          <NButton size="small" secondary @click="emit('update:show', false)">取消</NButton>
          <NButton
            size="small"
            type="primary"
            :loading="submitting || checking"
            :disabled="!canSubmit"
            @click="submitExport"
          >
            <template #icon><SmkIcon name="download" :size="14" /></template>
            {{ isTerrainMode ? '开始生成 Cesium 地形' : '开始拼接导出' }}
          </NButton>
        </NSpace>
      </div>
    </template>
  </NModal>
</template>

<style scoped>
.smk-exp-summary {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 10px 12px;
  border-radius: 8px;
  background: var(--smk-surface-2);
  border: 1px solid var(--smk-border);
}

.smk-exp-label {
  font-size: 12px;
  font-weight: 600;
  color: var(--smk-text-2);
  margin-bottom: 5px;
}

.smk-exp-hint {
  font-size: 11.5px;
  color: var(--smk-text-3);
  line-height: 1.5;
  margin-top: -5px;
}

.smk-exp-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 9px 12px;
  border-radius: 8px;
  background: var(--smk-surface-2);
  border: 1px solid var(--smk-border);
}

.smk-exp-box {
  padding: 10px 12px;
  border-radius: 8px;
  background: var(--smk-surface-2);
  border: 1px solid var(--smk-border);
}

.smk-exp-kpi-grid {
  display: grid;
  grid-template-columns: repeat(3, 1fr);
  gap: 10px;
}

.smk-exp-kpi {
  display: flex;
  flex-direction: column;
  gap: 2px;
  padding: 9px 11px;
  border-radius: 8px;
  background: var(--smk-surface-2);
  border: 1px solid var(--smk-border);
}

.smk-exp-kpi-label {
  font-size: 11px;
  color: var(--smk-text-3);
}

.smk-exp-kpi-val {
  font-size: 13.5px;
  font-weight: 700;
  color: var(--smk-text);
}

.smk-exp-kpi-sub {
  font-size: 10.5px;
  color: var(--smk-text-3);
}
</style>
