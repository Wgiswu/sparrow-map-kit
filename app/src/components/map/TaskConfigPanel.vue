<script setup lang="ts">
import { computed, onMounted, reactive, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import {
  NButton,
  NCheckbox,
  NCheckboxGroup,
  NInput,
  NInputNumber,
  NSelect,
  NSlider,
  NSpace,
  NSwitch,
  NTooltip,
} from 'naive-ui'
import { open as openDialog } from '@tauri-apps/plugin-dialog'
import { useDebounceFn } from '@vueuse/core'
import { useMapStore } from '@/stores/map'
import { useSourcesStore } from '@/stores/sources'
import { useTaskStore } from '@/stores/tasks'
import { isTauriRuntime } from '@/api/invoke'
import { getAppInfo } from '@/api/system'
import { createTileTask, estimateCover, getRegionBoundary } from '@/api/tasks'
import { notifyError, notifySuccess } from '@/api/error'
import type {
  EstimateResult,
  SourceInfo,
  TileOutputFormat,
  TileStorageMode,
} from '@/api/types'
import {
  CHINA_REGION,
  GLOBAL_REGION,
  buildBboxAreaSpec,
  buildGlobalAreaSpec,
} from '@/data/chinaRegions'
import { countVertices, mergeAreasToSpec, normalizeDatum, type AreaItem } from '@/utils/area'
import SmkIcon from '@/components/common/SmkIcon.vue'
import EstimateTable from './EstimateTable.vue'
import RegionPicker from './RegionPicker.vue'

const OUTPUT_PREFS_KEY = 'smk.downloadOutputPrefs.v1'

interface StoredOutputPrefs {
  storage?: TileStorageMode
  outputDir?: string
  outputFormat?: TileOutputFormat
  jpegQuality?: number
}

function loadOutputPrefs(): StoredOutputPrefs {
  try {
    const raw = localStorage.getItem(OUTPUT_PREFS_KEY)
    if (!raw) return {}
    const parsed: unknown = JSON.parse(raw)
    if (parsed && typeof parsed === 'object') {
      return parsed as StoredOutputPrefs
    }
    return {}
  } catch {
    return {}
  }
}

const emit = defineEmits<{
  zoomToArea: [area: AreaItem]
}>()

const router = useRouter()
const mapStore = useMapStore()
const sourcesStore = useSourcesStore()
const taskStore = useTaskStore()

const regionDrawerOpen = ref(false)
const areaEditOpen = ref(false)
const addSourceOpen = ref(false)
const customNameOpen = ref(false)
const quickApplying = ref<'global' | 'china' | null>(null)

const selectedDownloadSources = computed<SourceInfo[]>(() =>
  mapStore.downloadSourceIds
    .map((id) => sourcesStore.findById(id))
    .filter((s): s is SourceInfo => Boolean(s && s.enabled)),
)

const primarySource = computed<SourceInfo | undefined>(() => selectedDownloadSources.value[0])

const addableSourceOptions = computed(() =>
  sourcesStore.enabledSources
    .filter((s) => !mapStore.downloadSourceIds.includes(s.id))
    .map((s) => ({
      label: `${s.name} (${s.datum})`,
      value: s.id,
    })),
)

const pickerSourceId = ref<string | null>(null)

const activeAreaMeta = computed(() => {
  const a = mapStore.activeArea
  if (!a) return ''
  const pts = countVertices(a.geometry)
  const buf = a.bufferTiles > 0 ? ` · 外扩 +${a.bufferTiles}` : ''
  const datumLabel =
    normalizeDatum(a.datum) === normalizeDatum(mapStore.displayDatum)
      ? a.datum
      : `${a.datum} → ${mapStore.displayDatum}`
  return `${datumLabel} · ${pts} 顶点${buf}`
})

const areaDatumOptions = [
  { label: 'WGS84（国际 GPS / 标准 GeoJSON）', value: 'WGS84' },
  { label: 'GCJ02（国测局 / 高德 / DataV）', value: 'GCJ02' },
  { label: 'CGCS2000（天地图 / 国家 2000）', value: 'CGCS2000' },
  { label: 'BD09（百度坐标）', value: 'BD09' },
]

async function quickSelectPreset(scope: 'global' | 'china'): Promise<void> {
  quickApplying.value = scope
  try {
    if (scope === 'global') {
      const spec = buildGlobalAreaSpec()
      mapStore.setActiveArea({
        id: `region-global-${Date.now()}`,
        label: spec.label ?? '全球范围',
        datum: spec.datum,
        geometry: spec.geometry,
        bufferTiles: 0,
        visible: true,
        selected: true,
      })
      mapStore.requestFocusBbox(GLOBAL_REGION.bbox, 'WGS84')
      regionDrawerOpen.value = false
      notifySuccess('已设为下载区域：全球范围')
      return
    }

    let spec
    if (isTauriRuntime()) {
      try {
        spec = await getRegionBoundary(CHINA_REGION.adcode, false)
      } catch {
        spec = buildBboxAreaSpec(CHINA_REGION, '（离线外包框）')
      }
    } else {
      spec = buildBboxAreaSpec(CHINA_REGION)
    }

    mapStore.setActiveArea({
      id: `region-china-${Date.now()}`,
      label: spec.label ?? CHINA_REGION.name,
      datum: spec.datum,
      geometry: spec.geometry,
      bufferTiles: 0,
      visible: true,
      selected: true,
    })
    mapStore.requestFocusBbox(CHINA_REGION.bbox, spec.datum)
    regionDrawerOpen.value = false
    notifySuccess(`已设为下载区域：${spec.label ?? '中国全境'}`)
  } catch (e) {
    notifyError(e)
  } finally {
    quickApplying.value = null
  }
}

function onRegionApplied(): void {
  regionDrawerOpen.value = false
}

function onAddSource(id: string | null): void {
  if (!id) return
  mapStore.addDownloadSource(id)
  pickerSourceId.value = null
  addSourceOpen.value = false
}

function syncFromPreviewLayers(): void {
  if (!mapStore.syncDownloadSourcesFromCanvas()) {
    notifyError(new Error('当前画布未选择预览底图或叠加层，请直接点击「添加下载图源」'))
  }
}

const minZoomBound = computed(() => {
  if (selectedDownloadSources.value.length === 0) return 0
  return Math.max(...selectedDownloadSources.value.map((s) => s.zoom[0]))
})

const maxZoomBound = computed(() => {
  if (selectedDownloadSources.value.length === 0) return 18
  return Math.min(...selectedDownloadSources.value.map((s) => s.zoom[1]))
})

const zoomTicks = computed(() => {
  const lo = minZoomBound.value
  const hi = Math.max(lo, maxZoomBound.value)
  const span = hi - lo
  if (span <= 3) return [lo, hi]
  return [lo, Math.round(lo + span / 3), Math.round(lo + (span * 2) / 3), hi]
})

const zoomRange = ref<[number, number]>([10, 14])
const customZoomMode = ref(false)
const selectedZooms = ref<number[]>([10, 11, 12, 13, 14])

const taskPrefix = ref('')
const estimate = ref<EstimateResult | null>(null)
const estimating = ref(false)
const sampling = ref(false)
const submitting = ref(false)

const savedPrefs = loadOutputPrefs()
const defaultTilesDir = ref('')

const output = reactive<{
  storage: TileStorageMode
  outputDir: string
  outputFormat: TileOutputFormat
  jpegQuality: number
}>({
  storage: savedPrefs.storage === 'mbtiles' ? 'mbtiles' : 'directory',
  outputDir: typeof savedPrefs.outputDir === 'string' ? savedPrefs.outputDir : '',
  outputFormat:
    savedPrefs.outputFormat === 'png' ||
    savedPrefs.outputFormat === 'jpeg' ||
    savedPrefs.outputFormat === 'webp' ||
    savedPrefs.outputFormat === 'original'
      ? savedPrefs.outputFormat
      : 'original',
  jpegQuality:
    typeof savedPrefs.jpegQuality === 'number' &&
    savedPrefs.jpegQuality >= 1 &&
    savedPrefs.jpegQuality <= 100
      ? Math.round(savedPrefs.jpegQuality)
      : 85,
})

watch(
  output,
  (val) => {
    try {
      localStorage.setItem(OUTPUT_PREFS_KEY, JSON.stringify(val))
    } catch {
      // ignore
    }
  },
  { deep: true },
)

onMounted(async () => {
  if (!isTauriRuntime()) return
  try {
    const info = await getAppInfo()
    const sep = info.workspaceDir.includes('\\') ? '\\' : '/'
    const trimmed = info.workspaceDir.replace(/[\\/]+$/, '')
    defaultTilesDir.value = `${trimmed}${sep}tiles`
  } catch {
    // ignore
  }
})

const effectiveOutputDir = computed(() => {
  const custom = output.outputDir.trim()
  if (custom) return custom
  return defaultTilesDir.value || '默认工作区/tiles'
})

async function pickOutputDir(): Promise<void> {
  if (!isTauriRuntime()) {
    notifyError(new Error('选择本地保存目录需要在桌面端窗口中使用'))
    return
  }
  try {
    const picked = await openDialog({
      directory: true,
      multiple: false,
      title: '选择瓦片保存目录',
      defaultPath: output.outputDir.trim() || defaultTilesDir.value || undefined,
    })
    if (typeof picked === 'string' && picked.trim()) {
      output.outputDir = picked.trim()
    }
  } catch (e) {
    notifyError(e)
  }
}

watch(
  [() => mapStore.activeArea?.label, () => selectedDownloadSources.value.map((s) => s.id)],
  () => {
    const areaLabel = mapStore.activeArea?.label.trim() || '未命名区域'
    const now = new Date()
    const ymd = `${now.getFullYear()}${String(now.getMonth() + 1).padStart(2, '0')}${String(now.getDate()).padStart(2, '0')}`
    taskPrefix.value = `${areaLabel}-${ymd}`

    const loBound = minZoomBound.value
    const hiBound = Math.max(loBound, maxZoomBound.value)
    const lo = Math.max(loBound, Math.min(hiBound, zoomRange.value[0]))
    const hi = Math.max(lo, Math.min(hiBound, zoomRange.value[1]))
    zoomRange.value = [lo, hi]
  },
  { immediate: true },
)

const activeZooms = computed(() => {
  if (customZoomMode.value) {
    return [...selectedZooms.value]
      .filter((z) => z >= minZoomBound.value && z <= maxZoomBound.value)
      .sort((a, b) => a - b)
  }
  const [lo, hi] = zoomRange.value
  const arr: number[] = []
  for (let z = lo; z <= hi; z += 1) arr.push(z)
  return arr
})

const availableZoomCheckboxes = computed(() => {
  const arr: number[] = []
  for (let z = minZoomBound.value; z <= maxZoomBound.value; z += 1) arr.push(z)
  return arr
})

async function runEstimate(withSample: boolean): Promise<void> {
  if (!mapStore.activeArea || activeZooms.value.length === 0 || !primarySource.value) {
    estimate.value = null
    return
  }
  if (!isTauriRuntime()) {
    estimate.value = null
    return
  }
  if (withSample) sampling.value = true
  else estimating.value = true

  try {
    const areaSpec = mergeAreasToSpec([mapStore.activeArea], primarySource.value.datum)
    estimate.value = await estimateCover(
      primarySource.value.id,
      areaSpec,
      activeZooms.value,
      withSample,
    )
  } catch (e) {
    if (withSample) notifyError(e)
  } finally {
    estimating.value = false
    sampling.value = false
  }
}

const debouncedEstimate = useDebounceFn(() => {
  void runEstimate(false)
}, 300)

watch(
  [() => mapStore.activeArea, activeZooms, () => primarySource.value?.id],
  () => {
    debouncedEstimate()
  },
  { deep: true },
)

const canSubmit = computed(() => {
  if (!mapStore.activeArea) return false
  if (selectedDownloadSources.value.length === 0 || activeZooms.value.length === 0) return false
  return true
})

async function submitTasks(startImmediately: boolean): Promise<void> {
  if (!mapStore.activeArea || !canSubmit.value) return
  if (!isTauriRuntime()) {
    notifyError(new Error('创建和执行下载任务需要在桌面端窗口中进行'))
    return
  }

  submitting.value = true
  try {
    const prefix = taskPrefix.value.trim() || mapStore.activeArea.label.trim() || '下载区域'
    let created = 0

    for (const src of selectedDownloadSources.value) {
      const areaSpec = mergeAreasToSpec([mapStore.activeArea], src.datum)
      const zooms = activeZooms.value.filter((z) => z >= src.zoom[0] && z <= src.zoom[1])
      if (zooms.length === 0) continue

      await createTileTask(
        {
          version: 1,
          name: `${src.name}-${prefix}`,
          sourceId: src.id,
          area: areaSpec,
          zooms,
          options: {
            concurrency: null,
            qps: null,
            retries: 3,
            failureRounds: 3,
            adaptive: true,
            storage: output.storage,
            outputDir: output.outputDir.trim() || null,
            outputFormat: output.outputFormat,
            jpegQuality: Math.max(1, Math.min(100, Math.round(output.jpegQuality || 85))),
          },
        },
        startImmediately,
      )
      created += 1
    }

    await taskStore.refresh()
    if (startImmediately) {
      notifySuccess(`已创建 ${created} 个独立下载任务并开始下载`)
      void router.push('/tasks')
    } else {
      notifySuccess(`已加入队列（${created} 个任务）`)
    }
  } catch (e) {
    notifyError(e)
  } finally {
    submitting.value = false
  }
}
</script>

<template>
  <div class="smk-inspector-body">
    <div class="smk-inspector-scroll">
      <!-- ① 下载范围 -->
      <section class="smk-prop-section">
        <div class="smk-prop-head">
          <h2 class="smk-prop-title">下载范围</h2>
          <div class="smk-head-pills">
            <button
              type="button"
              class="smk-mini-pill"
              :disabled="quickApplying !== null"
              @click="quickSelectPreset('global')"
            >
              全球
            </button>
            <button
              type="button"
              class="smk-mini-pill"
              :disabled="quickApplying !== null"
              @click="quickSelectPreset('china')"
            >
              中国
            </button>
            <button
              type="button"
              class="smk-mini-pill"
              :class="{ 'is-active': regionDrawerOpen }"
              @click="regionDrawerOpen = !regionDrawerOpen"
            >
              省市区
            </button>
          </div>
        </div>

        <!-- 已选区域摘要条（左侧 3px 钴蓝细线锚点） -->
        <div v-if="mapStore.activeArea" class="smk-area-card">
          <span class="smk-area-stripe" />
          <div class="smk-area-main">
            <div class="smk-area-info">
              <div class="smk-area-name" :title="mapStore.activeArea.label">
                {{ mapStore.activeArea.label || '未命名区域' }}
              </div>
              <div class="smk-area-meta smk-mono">{{ activeAreaMeta }}</div>
            </div>
            <div class="smk-area-actions">
              <NTooltip trigger="hover">
                <template #trigger>
                  <button
                    type="button"
                    class="smk-row-icon-btn"
                    aria-label="定位到当前区域"
                    @click="emit('zoomToArea', mapStore.activeArea)"
                  >
                    <SmkIcon name="location" :size="14" />
                  </button>
                </template>
                定位到该区域
              </NTooltip>
              <NTooltip trigger="hover">
                <template #trigger>
                  <button
                    type="button"
                    class="smk-row-icon-btn"
                    :class="{ 'is-active': areaEditOpen }"
                    aria-label="编辑名称与外扩"
                    @click="areaEditOpen = !areaEditOpen"
                  >
                    <SmkIcon name="edit" :size="14" />
                  </button>
                </template>
                编辑名称、外扩圈数与显隐
              </NTooltip>
              <button
                type="button"
                class="smk-row-icon-btn is-danger"
                aria-label="清除当前区域"
                title="清除选区"
                @click="mapStore.clearArea()"
              >
                <SmkIcon name="x" :size="14" />
              </button>
            </div>
          </div>

          <div v-if="areaEditOpen" class="smk-area-edit">
            <div class="smk-prop-row">
              <span class="smk-prop-label">名称</span>
              <NInput v-model:value="mapStore.activeArea.label" size="small" />
            </div>
            <div class="smk-prop-row">
              <span class="smk-prop-label">源基准</span>
              <NSelect
                v-model:value="mapStore.activeArea.datum"
                size="small"
                :options="areaDatumOptions"
              />
            </div>
            <div class="smk-prop-row">
              <span class="smk-prop-label">外扩</span>
              <div style="display: flex; align-items: center; justify-content: space-between; gap: 8px">
                <NInputNumber
                  v-model:value="mapStore.activeArea.bufferTiles"
                  size="small"
                  :min="0"
                  :max="8"
                  style="width: 92px"
                />
                <label style="display: inline-flex; align-items: center; gap: 6px; font-size: 11.5px; color: var(--smk-text-2)">
                  <span>显示边界</span>
                  <NSwitch v-model:value="mapStore.activeArea.visible" size="small" />
                </label>
              </div>
            </div>
          </div>
        </div>

        <!-- 空选区引导 -->
        <button
          v-else-if="!regionDrawerOpen"
          type="button"
          class="smk-dashed-trigger"
          @click="regionDrawerOpen = true"
        >
          <SmkIcon name="search" :size="14" />
          <span>选择省市区，或在画布底部框选矩形 / 输 BBOX</span>
        </button>

        <!-- 内联省市区级联检索 -->
        <div v-if="regionDrawerOpen" class="smk-inline-panel">
          <RegionPicker compact @applied="onRegionApplied" />
        </div>
      </section>

      <!-- ② 下载图源 -->
      <section class="smk-prop-section">
        <div class="smk-prop-head">
          <h2 class="smk-prop-title">下载图源</h2>
          <span
            v-if="mapStore.followCanvasSources"
            style="font-size: 11px; color: var(--smk-text-3)"
          >
            默认跟随当前图源
          </span>
          <button v-else type="button" class="smk-link-action" @click="syncFromPreviewLayers">
            恢复跟随当前图源
          </button>
        </div>

        <div v-if="selectedDownloadSources.length > 0" class="smk-source-list">
          <div v-for="src in selectedDownloadSources" :key="src.id" class="smk-source-row">
            <div class="smk-source-left">
              <span class="smk-source-dot" />
              <span class="smk-source-name" :title="src.name">{{ src.name }}</span>
              <span class="smk-datum-badge smk-mono">{{ src.datum }}</span>
            </div>
            <button
              type="button"
              class="smk-row-icon-btn is-danger"
              aria-label="移除图源"
              title="移除该图源"
              @click="mapStore.removeDownloadSource(src.id)"
            >
              <SmkIcon name="x" :size="13" />
            </button>
          </div>
        </div>

        <div v-if="addSourceOpen || selectedDownloadSources.length === 0" style="margin-top: 6px">
          <NSelect
            v-model:value="pickerSourceId"
            size="small"
            filterable
            placeholder="搜索并选择要添加的下载图源…"
            :options="addableSourceOptions"
            @update:value="onAddSource"
          />
        </div>
        <button
          v-else-if="addableSourceOptions.length > 0"
          type="button"
          class="smk-dashed-trigger"
          style="margin-top: 8px; height: 32px"
          @click="addSourceOpen = true"
        >
          <SmkIcon name="plus" :size="14" />
          <span>添加下载图源</span>
        </button>
      </section>

      <!-- ③ 缩放级别 -->
      <section class="smk-prop-section">
        <div class="smk-prop-head">
          <h2 class="smk-prop-title">缩放级别</h2>
          <div style="display: inline-flex; align-items: center; gap: 6px">
            <span class="smk-zoom-val smk-mono">
              z{{ activeZooms[0] ?? '-' }} — z{{ activeZooms[activeZooms.length - 1] ?? '-' }}
            </span>
            <span class="smk-zoom-badge smk-mono">{{ activeZooms.length }} 级</span>
            <button
              type="button"
              class="smk-mini-pill"
              :class="{ 'is-active': customZoomMode }"
              @click="customZoomMode = !customZoomMode"
            >
              {{ customZoomMode ? '滑块' : '逐级' }}
            </button>
          </div>
        </div>

        <template v-if="!customZoomMode">
          <div style="padding: 4px 2px 0">
            <NSlider
              v-model:value="zoomRange"
              range
              :min="minZoomBound"
              :max="maxZoomBound"
              :step="1"
            />
            <div class="smk-zoom-ticks smk-mono">
              <span v-for="t in zoomTicks" :key="t">{{ t }}</span>
            </div>
          </div>
        </template>
        <NCheckboxGroup v-else v-model:value="selectedZooms">
          <NSpace :size="6">
            <NCheckbox v-for="z in availableZoomCheckboxes" :key="z" :value="z">
              {{ z }}
            </NCheckbox>
          </NSpace>
        </NCheckboxGroup>
      </section>

      <!-- ④ 输出属性（Figma 对齐式双列属性行） -->
      <section class="smk-prop-section">
        <div class="smk-prop-head">
          <h2 class="smk-prop-title">输出属性</h2>
          <button
            type="button"
            class="smk-link-action"
            @click="customNameOpen = !customNameOpen"
          >
            {{ customNameOpen ? '隐藏命名' : '自定义命名' }}
          </button>
        </div>

        <div class="smk-prop-grid">
          <!-- 行 1：存储 -->
          <div class="smk-prop-row">
            <span class="smk-prop-label">存储</span>
            <div class="smk-seg-track" style="grid-template-columns: 1.2fr 1fr">
              <button
                type="button"
                class="smk-seg-btn"
                :class="{ 'is-active': output.storage === 'directory' }"
                @click="output.storage = 'directory'"
              >
                散文件 {z}/{x}/{y}
              </button>
              <button
                type="button"
                class="smk-seg-btn"
                :class="{ 'is-active': output.storage === 'mbtiles' }"
                @click="output.storage = 'mbtiles'"
              >
                MBTiles
              </button>
            </div>
          </div>

          <!-- 行 2：格式 -->
          <div class="smk-prop-row">
            <span class="smk-prop-label">格式</span>
            <div class="smk-seg-track" style="grid-template-columns: repeat(4, 1fr)">
              <button
                v-for="fmt in [
                  { v: 'original', label: '原样' },
                  { v: 'png', label: 'PNG' },
                  { v: 'jpeg', label: 'JPG' },
                  { v: 'webp', label: 'WebP' },
                ] as const"
                :key="fmt.v"
                type="button"
                class="smk-seg-btn"
                style="padding: 5px 4px"
                :class="{ 'is-active': output.outputFormat === fmt.v }"
                @click="output.outputFormat = fmt.v"
              >
                {{ fmt.label }}
              </button>
            </div>
          </div>

          <!-- JPG 质量（条件展示） -->
          <div v-if="output.outputFormat === 'jpeg'" class="smk-prop-row">
            <span class="smk-prop-label">质量</span>
            <div style="display: flex; align-items: center; gap: 8px">
              <NSlider v-model:value="output.jpegQuality" :min="50" :max="100" :step="1" style="flex: 1" />
              <span class="smk-mono" style="font-size: 11px; color: var(--smk-text-2); width: 24px; text-align: right">
                {{ output.jpegQuality }}
              </span>
            </div>
          </div>

          <!-- 行 3：目录 -->
          <div class="smk-prop-row">
            <span class="smk-prop-label">目录</span>
            <div style="display: flex; align-items: center; gap: 6px; min-width: 0">
              <div class="smk-path-box smk-mono" :title="effectiveOutputDir">
                {{ effectiveOutputDir }}
              </div>
              <NTooltip trigger="hover">
                <template #trigger>
                  <button
                    type="button"
                    class="smk-square-btn"
                    aria-label="选择保存目录"
                    @click="pickOutputDir"
                  >
                    <SmkIcon name="folder" :size="14" />
                  </button>
                </template>
                选择本地保存目录
              </NTooltip>
              <NTooltip v-if="output.outputDir.trim()" trigger="hover">
                <template #trigger>
                  <button
                    type="button"
                    class="smk-square-btn"
                    aria-label="恢复默认目录"
                    @click="output.outputDir = ''"
                  >
                    <SmkIcon name="rotate-ccw" :size="13" />
                  </button>
                </template>
                恢复默认目录
              </NTooltip>
            </div>
          </div>

          <!-- 可选行 4：任务命名后缀 -->
          <div v-if="customNameOpen" class="smk-prop-row">
            <span class="smk-prop-label">命名</span>
            <NInput v-model:value="taskPrefix" size="small" placeholder="自动拼接图源名" />
          </div>
        </div>
      </section>

      <!-- ⑤ 覆盖估算 -->
      <section class="smk-prop-section">
        <div class="smk-prop-head">
          <h2 class="smk-prop-title">覆盖估算</h2>
          <button
            type="button"
            class="smk-link-action"
            :disabled="!mapStore.activeArea || !primarySource || sampling"
            @click="runEstimate(true)"
          >
            {{ sampling ? '抽样测算中…' : '实测抽样校准' }}
          </button>
        </div>

        <EstimateTable
          :estimate="estimate"
          :source="primarySource"
          :output-format="output.outputFormat"
          :jpeg-quality="output.jpegQuality"
          :loading="estimating"
          :sampling="sampling"
          :source-count="selectedDownloadSources.length"
          :has-area="Boolean(mapStore.activeArea)"
        />
      </section>
    </div>

    <!-- 吸底固定操作区 -->
    <div class="smk-inspector-footer">
      <NButton
        style="height: 36px; padding: 0 16px"
        :disabled="!canSubmit"
        :loading="submitting"
        @click="submitTasks(false)"
      >
        加入队列
      </NButton>
      <NButton
        type="primary"
        style="flex: 1; height: 36px"
        :disabled="!canSubmit"
        :loading="submitting"
        @click="submitTasks(true)"
      >
        <template #icon><SmkIcon name="download" :size="15" /></template>
        开始下载
        <template v-if="selectedDownloadSources.length > 1">
          （{{ selectedDownloadSources.length }}）
        </template>
      </NButton>
    </div>
  </div>
</template>

<style scoped>
.smk-inspector-body {
  display: flex;
  flex-direction: column;
  height: 100%;
  min-height: 0;
}

.smk-inspector-scroll {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
}

.smk-prop-section {
  padding: 14px 16px;
  border-bottom: 1px solid var(--smk-border);
}

.smk-prop-section:last-child {
  border-bottom: none;
}

.smk-prop-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  margin-bottom: 10px;
}

.smk-prop-title {
  margin: 0;
  font-size: 11.5px;
  font-weight: 600;
  letter-spacing: 0.03em;
  color: var(--smk-text-2);
}

.smk-head-pills {
  display: inline-flex;
  align-items: center;
  gap: 4px;
}

.smk-mini-pill {
  border: none;
  background: var(--smk-surface-2);
  color: var(--smk-text-2);
  font-size: 11.5px;
  font-weight: 500;
  height: 22px;
  padding: 0 8px;
  border-radius: 5px;
  cursor: pointer;
  transition: background-color 0.14s ease, color 0.14s ease;
}

.smk-mini-pill:hover:not(:disabled) {
  background: var(--smk-surface-hover);
  color: var(--smk-text);
}

.smk-mini-pill.is-active {
  background: var(--smk-accent-pill);
  color: var(--smk-accent-pill-text);
  font-weight: 600;
}

.smk-link-action {
  border: none;
  background: transparent;
  padding: 0;
  font-size: 12px;
  font-weight: 500;
  color: var(--smk-accent-deep);
  cursor: pointer;
}

.smk-link-action:hover:not(:disabled) {
  text-decoration: underline;
}

.smk-link-action:disabled {
  color: var(--smk-text-3);
  cursor: not-allowed;
}

/* 左侧 3px 钴蓝细线选区卡 */
.smk-area-card {
  position: relative;
  border-radius: 8px;
  background: var(--smk-surface-2);
  border: 1px solid var(--smk-border);
  overflow: hidden;
}

.smk-area-stripe {
  position: absolute;
  left: 0;
  top: 0;
  bottom: 0;
  width: 3.5px;
  background: var(--smk-accent);
}

.smk-area-main {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 9px 8px 9px 13px;
}

.smk-area-info {
  min-width: 0;
  flex: 1;
}

.smk-area-name {
  font-size: 13.5px;
  font-weight: 600;
  color: var(--smk-text);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.smk-area-meta {
  font-size: 11px;
  color: var(--smk-text-3);
  margin-top: 2px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.smk-area-actions {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  flex-shrink: 0;
}

.smk-area-edit {
  padding: 9px 10px 10px 13px;
  border-top: 1px solid var(--smk-border);
  background: var(--smk-surface);
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.smk-row-icon-btn {
  width: 26px;
  height: 26px;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--smk-text-2);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  transition: background-color 0.12s ease, color 0.12s ease;
}

.smk-row-icon-btn:hover,
.smk-row-icon-btn.is-active {
  background: var(--smk-surface);
  color: var(--smk-text);
}

.smk-row-icon-btn.is-danger:hover {
  background: var(--smk-crimson-soft);
  color: var(--smk-crimson);
}

.smk-dashed-trigger {
  width: 100%;
  min-height: 36px;
  padding: 6px 10px;
  border-radius: 8px;
  border: 1px dashed var(--smk-border-strong);
  background: transparent;
  color: var(--smk-text-2);
  font-size: 12px;
  font-weight: 500;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 6px;
  cursor: pointer;
  transition: border-color 0.14s ease, color 0.14s ease, background-color 0.14s ease;
}

.smk-dashed-trigger:hover {
  border-color: var(--smk-accent);
  color: var(--smk-accent-deep);
  background: var(--smk-accent-soft);
}

.smk-inline-panel {
  margin-top: 10px;
  padding: 10px;
  border-radius: 8px;
  background: var(--smk-surface-2);
  border: 1px solid var(--smk-border);
}

/* 已选图源行 */
.smk-source-list {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.smk-source-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 7px 7px 7px 11px;
  border-radius: 8px;
  background: var(--smk-surface-2);
  border: 1px solid var(--smk-border);
}

.smk-source-left {
  display: flex;
  align-items: center;
  gap: 7px;
  min-width: 0;
  flex: 1;
}

.smk-source-dot {
  width: 7px;
  height: 7px;
  border-radius: 999px;
  background: var(--smk-accent);
  flex-shrink: 0;
}

.smk-source-name {
  font-size: 12.5px;
  font-weight: 500;
  color: var(--smk-text);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.smk-datum-badge {
  padding: 1px 5px;
  border-radius: 4px;
  background: var(--smk-surface);
  border: 1px solid var(--smk-border);
  font-size: 10px;
  color: var(--smk-text-2);
  flex-shrink: 0;
}

/* 缩放级别读数与刻度 */
.smk-zoom-val {
  font-size: 12.5px;
  font-weight: 600;
  color: var(--smk-text);
}

.smk-zoom-badge {
  padding: 1px 6px;
  border-radius: 5px;
  background: var(--smk-accent-pill);
  color: var(--smk-accent-pill-text);
  font-size: 11px;
  font-weight: 600;
}

.smk-zoom-ticks {
  display: flex;
  justify-content: space-between;
  font-size: 10.5px;
  color: var(--smk-text-3);
  margin-top: 2px;
}

/* Figma 对齐双列属性行 */
.smk-prop-grid {
  display: flex;
  flex-direction: column;
  gap: 9px;
}

.smk-prop-row {
  display: grid;
  grid-template-columns: 44px 1fr;
  align-items: center;
  gap: 8px;
}

.smk-prop-label {
  font-size: 12px;
  color: var(--smk-text-2);
  white-space: nowrap;
}

.smk-path-box {
  flex: 1;
  min-width: 0;
  height: 30px;
  padding: 0 9px;
  border-radius: 7px;
  background: var(--smk-surface-2);
  border: 1px solid var(--smk-border);
  display: flex;
  align-items: center;
  font-size: 11px;
  color: var(--smk-text);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.smk-square-btn {
  width: 30px;
  height: 30px;
  border-radius: 7px;
  border: 1px solid var(--smk-border);
  background: var(--smk-surface-2);
  color: var(--smk-text-2);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  flex-shrink: 0;
  transition: background-color 0.12s ease, color 0.12s ease, border-color 0.12s ease;
}

.smk-square-btn:hover {
  background: var(--smk-surface-hover);
  border-color: var(--smk-border-strong);
  color: var(--smk-text);
}

/* 吸底操作区 */
.smk-inspector-footer {
  flex-shrink: 0;
  padding: 12px 14px;
  border-top: 1px solid var(--smk-border);
  background: var(--smk-surface);
  display: flex;
  align-items: center;
  gap: 10px;
}
</style>
