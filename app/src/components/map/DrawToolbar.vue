<script setup lang="ts">
import { computed, reactive, ref } from 'vue'
import {
  NButton,
  NForm,
  NFormItem,
  NInput,
  NInputNumber,
  NModal,
  NSelect,
  NSpace,
  NTooltip,
} from 'naive-ui'
import { open as openDialog } from '@tauri-apps/plugin-dialog'
import { isTauriRuntime } from '@/api/invoke'
import { importArea } from '@/api/tasks'
import { notifyError, notifySuccess } from '@/api/error'
import { useMapStore } from '@/stores/map'
import {
  MAX_MERCATOR_LAT,
  buildBbox0360Geometry,
  computeAreaBbox,
  type AreaItem,
} from '@/utils/area'
import type { Datum } from '@/api/types'
import SmkIcon, { type IconName } from '@/components/common/SmkIcon.vue'

export type DrawMode = 'static' | 'rectangle'

defineProps<{
  activeMode: DrawMode
  geojsonPreview: string
}>()

const emit = defineEmits<{
  'update:activeMode': [mode: DrawMode]
  deleteSelected: []
  resetView: []
}>()

const mapStore = useMapStore()

const bboxModalOpen = ref(false)
const geojsonModalOpen = ref(false)
const bboxForm = reactive<{
  label: string
  startLng: number | null
  endLng: number | null
  startLat: number | null
  endLat: number | null
  datum: Datum
}>({
  label: 'BBOX 范围',
  startLng: 116.25,
  endLng: 116.55,
  startLat: 39.82,
  endLat: 40.02,
  datum: 'WGS84',
})

const lngError = computed(() => {
  if (bboxForm.startLng === null || bboxForm.endLng === null) return '请输入开始与截止经度'
  if (bboxForm.startLng < 0 || bboxForm.startLng > 360 || bboxForm.endLng < 0 || bboxForm.endLng > 360) {
    return '经度范围必须在 0° – 360° 之间'
  }
  if (bboxForm.endLng <= bboxForm.startLng) return '截止经度必须大于开始经度'
  return ''
})

const latError = computed(() => {
  if (bboxForm.startLat === null || bboxForm.endLat === null) return '请输入开始与截止纬度'
  if (
    bboxForm.startLat < -MAX_MERCATOR_LAT ||
    bboxForm.startLat > MAX_MERCATOR_LAT ||
    bboxForm.endLat < -MAX_MERCATOR_LAT ||
    bboxForm.endLat > MAX_MERCATOR_LAT
  ) {
    return `纬度范围必须在 -${MAX_MERCATOR_LAT}° – ${MAX_MERCATOR_LAT}° 之间`
  }
  if (bboxForm.endLat <= bboxForm.startLat) return '截止纬度必须大于开始纬度'
  return ''
})

const drawTools: Array<{ mode: DrawMode; icon: IconName; tip: string }> = [
  { mode: 'static', icon: 'cursor', tip: '浏览 / 平移地图' },
  { mode: 'rectangle', icon: 'rect', tip: '绘制矩形区域（替换当前区域）' },
]

async function handleImportFile(): Promise<void> {
  if (!isTauriRuntime()) {
    notifyError(new Error('文件对话框需要在桌面端窗口中使用，当前可使用「BBOX」或「快捷选区」'))
    return
  }
  try {
    const selected = await openDialog({
      multiple: false,
      filters: [
        { name: '空间矢量文件', extensions: ['geojson', 'json', 'kml', 'zip', 'shp'] },
      ],
    })
    if (typeof selected !== 'string' || !selected) return
    const areas = await importArea(selected)
    const first = areas[0]
    if (!first) {
      notifyError(new Error('文件中未找到有效的多边形面要素'))
      return
    }
    const mergedPolygons = areas.flatMap((a) => a.geometry.polygons)
    const item = {
      id: `imp-${Date.now()}`,
      label: first.label ?? '导入矢量区域',
      datum: first.datum,
      geometry: { polygons: mergedPolygons },
      bufferTiles: first.bufferTiles,
      visible: true,
      selected: true,
    }
    mapStore.setActiveArea(item)
    const bbox = computeAreaBbox(item.geometry)
    if (bbox) mapStore.requestFocusBbox(bbox, item.datum)
    notifySuccess(
      areas.length > 1
        ? `已将 ${areas.length} 个要素合并设为当前下载区域`
        : `已导入并设为当前下载区域：${item.label}`,
    )
  } catch (e) {
    notifyError(e)
  }
}

function submitBbox(): void {
  if (lngError.value) {
    notifyError(new Error(lngError.value))
    return
  }
  if (latError.value) {
    notifyError(new Error(latError.value))
    return
  }
  try {
    const { geometry, focusBbox } = buildBbox0360Geometry({
      startLng: bboxForm.startLng ?? 0,
      endLng: bboxForm.endLng ?? 0,
      startLat: bboxForm.startLat ?? 0,
      endLat: bboxForm.endLat ?? 0,
    })
    const item: AreaItem = {
      id: `bbox-${Date.now()}`,
      label: bboxForm.label.trim() || 'BBOX 范围',
      datum: bboxForm.datum,
      geometry,
      bufferTiles: 0,
      visible: true,
      selected: true,
    }
    mapStore.setActiveArea(item)
    mapStore.requestFocusBbox(focusBbox, item.datum)
    bboxModalOpen.value = false
    notifySuccess(`已设为当前下载区域：${item.label}`)
  } catch (e) {
    notifyError(e)
  }
}

async function copyGeoJson(text: string): Promise<void> {
  await navigator.clipboard.writeText(text)
  notifySuccess('GeoJSON 已复制')
}
</script>

<template>
  <div>
    <!-- Figma 风格画布底部居中悬浮工具坞 -->
    <div class="smk-hud-pill smk-draw-dock">
      <NTooltip v-for="t in drawTools" :key="t.mode" trigger="hover" placement="top">
        <template #trigger>
          <button
            type="button"
            class="smk-dock-btn"
            :class="{ 'is-active': activeMode === t.mode }"
            :aria-label="t.tip"
            @click="emit('update:activeMode', t.mode)"
          >
            <SmkIcon :name="t.icon" :size="15" />
          </button>
        </template>
        {{ t.tip }}
      </NTooltip>

      <NTooltip trigger="hover" placement="top">
        <template #trigger>
          <button
            type="button"
            class="smk-dock-btn"
            aria-label="输入经纬度范围 BBOX"
            @click="bboxModalOpen = true"
          >
            <SmkIcon name="bbox" :size="15" />
          </button>
        </template>
        输入经纬度外包框 (BBOX)
      </NTooltip>

      <NTooltip trigger="hover" placement="top">
        <template #trigger>
          <button
            type="button"
            class="smk-dock-btn"
            aria-label="导入矢量文件"
            @click="handleImportFile"
          >
            <SmkIcon name="upload" :size="15" />
          </button>
        </template>
        导入 GeoJSON / KML / SHP / ZIP
      </NTooltip>

      <div class="smk-dock-sep" />

      <NTooltip trigger="hover" placement="top">
        <template #trigger>
          <button
            type="button"
            class="smk-dock-btn"
            :class="{ 'is-tinted': mapStore.tileGridEnabled }"
            aria-label="切换瓦片网格"
            @click="mapStore.tileGridEnabled = !mapStore.tileGridEnabled"
          >
            <SmkIcon name="grid" :size="15" />
          </button>
        </template>
        显示 / 隐藏瓦片网格线（视口 ≤ 2000 瓦片）
      </NTooltip>

      <NTooltip trigger="hover" placement="top">
        <template #trigger>
          <button
            type="button"
            class="smk-dock-btn"
            aria-label="查看当前区域 GeoJSON"
            @click="geojsonModalOpen = true"
          >
            <SmkIcon name="code" :size="15" />
          </button>
        </template>
        查看 / 复制当前区域 GeoJSON
      </NTooltip>

      <NTooltip trigger="hover" placement="top">
        <template #trigger>
          <button
            type="button"
            class="smk-dock-btn"
            aria-label="重置地图视角"
            @click="emit('resetView')"
          >
            <SmkIcon name="rotate-ccw" :size="15" />
          </button>
        </template>
        复位默认视角与缩放级别
      </NTooltip>

      <NTooltip trigger="hover" placement="top">
        <template #trigger>
          <button
            type="button"
            class="smk-dock-btn is-danger"
            aria-label="清除当前区域"
            @click="emit('deleteSelected')"
          >
            <SmkIcon name="trash" :size="15" />
          </button>
        </template>
        清除当前下载区域
      </NTooltip>
    </div>

    <NModal v-model:show="bboxModalOpen" preset="dialog" title="输入经纬度范围 (BBOX)">
      <NForm label-placement="left" label-width="96" size="small" style="margin-top: 8px">
        <NFormItem label="区域标签"><NInput v-model:value="bboxForm.label" /></NFormItem>
        <NFormItem label="坐标基准">
          <NSelect
            v-model:value="bboxForm.datum"
            :options="[
              { label: 'WGS84', value: 'WGS84' },
              { label: 'GCJ02', value: 'GCJ02' },
              { label: 'BD09', value: 'BD09' },
              { label: 'CGCS2000', value: 'CGCS2000' },
            ]"
          />
        </NFormItem>
        <NFormItem label="开始经度">
          <NInputNumber
            v-model:value="bboxForm.startLng"
            :min="0"
            :max="360"
            :step="0.1"
            placeholder="0 – 360"
            style="width: 100%"
          >
            <template #suffix>°</template>
          </NInputNumber>
        </NFormItem>
        <NFormItem
          label="截止经度"
          :validation-status="lngError ? 'error' : undefined"
          :feedback="lngError || undefined"
        >
          <NInputNumber
            v-model:value="bboxForm.endLng"
            :min="0"
            :max="360"
            :step="0.1"
            placeholder="须大于开始经度"
            style="width: 100%"
          >
            <template #suffix>°</template>
          </NInputNumber>
        </NFormItem>
        <NFormItem label="开始纬度">
          <NInputNumber
            v-model:value="bboxForm.startLat"
            :min="-MAX_MERCATOR_LAT"
            :max="MAX_MERCATOR_LAT"
            :step="0.1"
            placeholder="-85.05 – 85.05"
            style="width: 100%"
          >
            <template #suffix>°</template>
          </NInputNumber>
        </NFormItem>
        <NFormItem
          label="截止纬度"
          :validation-status="latError ? 'error' : undefined"
          :feedback="latError || undefined"
        >
          <NInputNumber
            v-model:value="bboxForm.endLat"
            :min="-MAX_MERCATOR_LAT"
            :max="MAX_MERCATOR_LAT"
            :step="0.1"
            placeholder="须大于开始纬度"
            style="width: 100%"
          >
            <template #suffix>°</template>
          </NInputNumber>
        </NFormItem>
      </NForm>
      <div style="font-size: 11.5px; color: var(--smk-text-3); line-height: 1.5; margin-top: 2px">
        经度采用 0°–360°（0°–180° 为东经，180°–360° 对应西经 -180°–0°），且截止值须大于开始值。
      </div>
      <template #action>
        <NButton @click="bboxModalOpen = false">取消</NButton>
        <NButton type="primary" :disabled="Boolean(lngError || latError)" @click="submitBbox">
          设为下载区域
        </NButton>
      </template>
    </NModal>

    <NModal
      v-model:show="geojsonModalOpen"
      preset="card"
      :title="`当前区域 GeoJSON（${mapStore.displayDatum}）`"
      style="width: 560px"
    >
      <NSpace vertical>
        <pre
          class="smk-mono"
          style="
            max-height: 360px;
            overflow: auto;
            font-size: 11.5px;
            background: var(--smk-surface-2);
            border: 1px solid var(--smk-border);
            padding: 12px;
            border-radius: 8px;
            margin: 0;
          "
        >{{ geojsonPreview }}</pre>
        <NButton size="small" type="primary" @click="copyGeoJson(geojsonPreview)">
          <template #icon><SmkIcon name="copy" :size="13" /></template>
          复制 GeoJSON
        </NButton>
      </NSpace>
    </NModal>
  </div>
</template>

<style scoped>
.smk-draw-dock {
  display: inline-flex;
  align-items: center;
  flex-wrap: nowrap;
  gap: 3px;
  padding: 4px 6px;
}

.smk-dock-btn {
  width: 32px;
  height: 32px;
  border: none;
  border-radius: 999px;
  background: transparent;
  color: var(--smk-text-2);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  flex-shrink: 0;
  transition: background-color 0.15s ease, color 0.15s ease;
}

.smk-dock-btn:hover {
  background: var(--smk-surface-2);
  color: var(--smk-text);
}

.smk-dock-btn.is-active {
  background: var(--smk-accent-solid);
  color: var(--smk-on-accent);
  box-shadow: var(--smk-accent-glow);
}

.smk-dock-btn.is-tinted {
  background: var(--smk-accent-pill);
  color: var(--smk-accent-pill-text);
}

.smk-dock-btn.is-danger:hover {
  background: var(--smk-crimson-soft);
  color: var(--smk-crimson);
}

.smk-dock-sep {
  width: 1px;
  height: 18px;
  background: var(--smk-border-strong);
  margin: 0 3px;
  flex-shrink: 0;
}
</style>
