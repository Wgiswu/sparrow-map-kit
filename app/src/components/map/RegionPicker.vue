<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { NButton, NInput, NSelect, NSpin, NTag } from 'naive-ui'
import { isTauriRuntime } from '@/api/invoke'
import { getRegionBoundary, getRegionChildren } from '@/api/tasks'
import { notifyError, notifySuccess } from '@/api/error'
import type { RegionItem } from '@/api/types'
import {
  CHINA_CHILDREN_FALLBACK,
  CHINA_PROVINCES_FALLBACK,
  CHINA_REGION,
  GLOBAL_REGION,
  allFallbackRegions,
  buildBboxAreaSpec,
  buildGlobalAreaSpec,
  regionItemDatum,
} from '@/data/chinaRegions'
import { useMapStore } from '@/stores/map'
import SmkIcon from '@/components/common/SmkIcon.vue'

const props = defineProps<{
  compact?: boolean
}>()

const emit = defineEmits<{
  switchTab: [tab: 'layers' | 'regions' | 'area']
  applied: []
}>()

const mapStore = useMapStore()

const searchQuery = ref('')
const boundaryMode = ref<'admin' | 'bbox'>('admin')
const presetScope = ref<'global' | 'china' | 'cascade'>('cascade')

const provinces = ref<RegionItem[]>(CHINA_PROVINCES_FALLBACK)
const cities = ref<RegionItem[]>([])
const districts = ref<RegionItem[]>([])

const selectedProvince = ref<string | null>(null)
const selectedCity = ref<string | null>(null)
const selectedDistrict = ref<string | null>(null)

const loadingChildren = ref(false)
const applying = ref(false)

/** 记录所有加载过的区划节点，支持关键字即时检索 */
const knownRegions = ref<Map<string, RegionItem>>(
  new Map(allFallbackRegions().map((item) => [item.adcode, item])),
)

function rememberRegions(list: RegionItem[]): void {
  const next = new Map(knownRegions.value)
  for (const item of list) {
    next.set(item.adcode, item)
  }
  knownRegions.value = next
}

async function fetchChildren(adcode: string): Promise<RegionItem[]> {
  if (isTauriRuntime()) {
    try {
      const remote = await getRegionChildren(adcode)
      if (remote.length > 0) {
        rememberRegions(remote)
        return remote
      }
      return []
    } catch {
      // 网络不可用时无缝回退至离线索引
    }
  }
  return CHINA_CHILDREN_FALLBACK[adcode] ?? []
}

onMounted(async () => {
  const loaded = await fetchChildren('100000')
  if (loaded.length > 0) {
    provinces.value = loaded
  }
})

async function onProvinceChange(adcode: string | null): Promise<void> {
  selectedProvince.value = adcode
  selectedCity.value = null
  selectedDistrict.value = null
  cities.value = []
  districts.value = []
  presetScope.value = adcode ? 'cascade' : 'china'

  if (!adcode) return
  loadingChildren.value = true
  try {
    const children = await fetchChildren(adcode)
    // 直辖市（如北京/上海/重庆/天津）下级直接是 district，若全是 district 直接放到区/县列表
    const isDirectDistricts = children.length > 0 && children.every((c) => c.level === 'district')
    if (isDirectDistricts) {
      cities.value = []
      districts.value = children
    } else {
      cities.value = children
      districts.value = []
    }
  } finally {
    loadingChildren.value = false
  }
}

async function onCityChange(adcode: string | null): Promise<void> {
  selectedCity.value = adcode
  selectedDistrict.value = null
  districts.value = []
  if (!adcode) return

  loadingChildren.value = true
  try {
    districts.value = await fetchChildren(adcode)
  } finally {
    loadingChildren.value = false
  }
}

function onDistrictChange(adcode: string | null): void {
  selectedDistrict.value = adcode
}

function selectPreset(scope: 'global' | 'china'): void {
  presetScope.value = scope
  selectedProvince.value = null
  selectedCity.value = null
  selectedDistrict.value = null
  cities.value = []
  districts.value = []
}

const provinceOptions = computed(() =>
  provinces.value.map((p) => ({ label: p.name, value: p.adcode })),
)

const cityOptions = computed(() =>
  cities.value.map((c) => ({ label: c.name, value: c.adcode })),
)

const districtOptions = computed(() =>
  districts.value.map((d) => ({ label: d.name, value: d.adcode })),
)

const searchMatches = computed(() => {
  const q = searchQuery.value.trim().toLowerCase()
  if (!q) return []
  return Array.from(knownRegions.value.values())
    .filter((item) => item.name.toLowerCase().includes(q) || item.adcode.includes(q))
    .slice(0, 8)
})

const selectedItem = computed<RegionItem>(() => {
  if (presetScope.value === 'global') return GLOBAL_REGION
  if (selectedDistrict.value) {
    const found =
      districts.value.find((d) => d.adcode === selectedDistrict.value) ??
      knownRegions.value.get(selectedDistrict.value)
    if (found) return found
  }
  if (selectedCity.value) {
    const found =
      cities.value.find((c) => c.adcode === selectedCity.value) ??
      knownRegions.value.get(selectedCity.value)
    if (found) return found
  }
  if (selectedProvince.value) {
    const found =
      provinces.value.find((p) => p.adcode === selectedProvince.value) ??
      knownRegions.value.get(selectedProvince.value)
    if (found) return found
  }
  return CHINA_REGION
})

const breadcrumb = computed(() => {
  if (presetScope.value === 'global') return '全球范围 (Web Mercator)'
  const parts = ['中国']
  const prov = selectedProvince.value
    ? provinces.value.find((p) => p.adcode === selectedProvince.value)
    : undefined
  const city = selectedCity.value
    ? cities.value.find((c) => c.adcode === selectedCity.value)
    : undefined
  const dist = selectedDistrict.value
    ? districts.value.find((d) => d.adcode === selectedDistrict.value)
    : undefined
  if (prov) parts.push(prov.name)
  if (city) parts.push(city.name)
  if (dist) parts.push(dist.name)
  if (parts.length === 1) return '中国全境'
  return parts.join(' / ')
})

const levelLabel = (level: string): string => {
  switch (level) {
    case 'global':
      return '全球'
    case 'country':
      return '国家'
    case 'province':
      return '省级'
    case 'city':
      return '地市'
    default:
      return '区县'
  }
}

async function pickSearchMatch(item: RegionItem): Promise<void> {
  searchQuery.value = ''
  if (item.adcode === 'global') {
    selectPreset('global')
    return
  }
  if (item.adcode === '100000') {
    selectPreset('china')
    return
  }
  presetScope.value = 'cascade'
  if (item.level === 'province') {
    await onProvinceChange(item.adcode)
  } else if (item.level === 'city') {
    if (item.parentAdcode) {
      await onProvinceChange(item.parentAdcode)
    }
    await onCityChange(item.adcode)
  } else {
    const parent = item.parentAdcode ? knownRegions.value.get(item.parentAdcode) : undefined
    if (parent?.level === 'city' && parent.parentAdcode) {
      await onProvinceChange(parent.parentAdcode)
      await onCityChange(parent.adcode)
    } else if (item.parentAdcode) {
      await onProvinceChange(item.parentAdcode)
    }
    selectedDistrict.value = item.adcode
  }
  mapStore.requestFocusBbox(item.bbox, regionItemDatum(item))
}

function locateSelected(): void {
  mapStore.requestFocusBbox(selectedItem.value.bbox, regionItemDatum(selectedItem.value))
}

async function applyAsDownloadArea(): Promise<void> {
  const item = selectedItem.value
  applying.value = true
  try {
    let spec
    if (item.adcode === 'global') {
      spec = buildGlobalAreaSpec()
    } else if (isTauriRuntime()) {
      try {
        spec = await getRegionBoundary(item.adcode, boundaryMode.value === 'bbox')
      } catch {
        spec = buildBboxAreaSpec(
          item,
          boundaryMode.value === 'bbox' ? ' · 外包矩形' : '（离线外包框）',
        )
      }
    } else {
      spec = buildBboxAreaSpec(
        item,
        boundaryMode.value === 'bbox' ? ' · 外包矩形' : '',
      )
    }

    const areaItem = {
      id: `region-${item.adcode}-${Date.now()}`,
      label: spec.label ?? item.name,
      datum: spec.datum,
      geometry: spec.geometry,
      bufferTiles: 0,
      visible: true,
      selected: true,
    }
    mapStore.setActiveArea(areaItem)
    mapStore.pendingFocusArea = areaItem
    notifySuccess(`已设为下载区域：${areaItem.label}`)
    emit('applied')
  } catch (e) {
    notifyError(e)
  } finally {
    applying.value = false
  }
}
</script>

<template>
  <div style="display: flex; flex-direction: column; gap: 10px">
    <!-- 快捷预设：全球范围 / 中国全境（非紧凑内嵌模式下显示） -->
    <div v-if="!props.compact" style="display: grid; grid-template-columns: 1fr 1fr; gap: 6px">
      <button
        type="button"
        class="smk-preset-btn"
        :class="{ 'is-active': presetScope === 'global' }"
        @click="selectPreset('global')"
      >
        <SmkIcon name="globe" :size="14" />
        <span>全球范围</span>
      </button>
      <button
        type="button"
        class="smk-preset-btn"
        :class="{ 'is-active': presetScope === 'china' && !selectedProvince }"
        @click="selectPreset('china')"
      >
        <SmkIcon name="pin" :size="14" />
        <span>中国全境</span>
      </button>
    </div>

    <!-- 关键字搜索 -->
    <div style="position: relative">
      <NInput
        v-model:value="searchQuery"
        size="small"
        clearable
        placeholder="搜索省 / 市 / 区县或编码…"
      >
        <template #prefix>
          <SmkIcon name="search" :size="14" style="color: var(--smk-text-3)" />
        </template>
      </NInput>

      <div
        v-if="searchMatches.length > 0"
        style="
          position: absolute;
          top: calc(100% + 4px);
          left: 0;
          right: 0;
          z-index: 25;
          background: var(--smk-surface);
          border: 1px solid var(--smk-border-strong);
          border-radius: 10px;
          box-shadow: var(--smk-shadow);
          padding: 4px;
          max-height: 210px;
          overflow-y: auto;
        "
      >
        <button
          v-for="item in searchMatches"
          :key="item.adcode"
          type="button"
          class="smk-search-row"
          @click="pickSearchMatch(item)"
        >
          <span style="font-weight: 500; color: var(--smk-text)">{{ item.name }}</span>
          <span style="display: inline-flex; align-items: center; gap: 6px">
            <span class="smk-mono" style="font-size: 10.5px; color: var(--smk-text-3)">
              {{ item.adcode }}
            </span>
            <NTag size="tiny" :bordered="false">{{ levelLabel(item.level) }}</NTag>
          </span>
        </button>
      </div>
    </div>

    <!-- 四级联动：国家（中国）→ 省 → 市 → 区县 -->
    <NSpin :show="loadingChildren" size="small">
      <div style="display: flex; flex-direction: column; gap: 7px">
        <div class="smk-cascade-row">
          <span class="smk-cascade-label">国家</span>
          <div class="smk-locked-field">
            <span>中国 (CN)</span>
            <SmkIcon name="lock" :size="12" style="color: var(--smk-text-3)" />
          </div>
        </div>

        <div class="smk-cascade-row">
          <span class="smk-cascade-label">省 / 直辖市</span>
          <NSelect
            :value="selectedProvince"
            size="small"
            clearable
            filterable
            placeholder="选择省份或直辖市"
            :options="provinceOptions"
            @update:value="onProvinceChange"
          />
        </div>

        <div v-if="cities.length > 0" class="smk-cascade-row">
          <span class="smk-cascade-label">市 / 地级市</span>
          <NSelect
            :value="selectedCity"
            size="small"
            clearable
            filterable
            placeholder="全部地市（可选）"
            :options="cityOptions"
            @update:value="onCityChange"
          />
        </div>

        <div v-if="districts.length > 0" class="smk-cascade-row">
          <span class="smk-cascade-label">区 / 县</span>
          <NSelect
            :value="selectedDistrict"
            size="small"
            clearable
            filterable
            placeholder="全部区县（可选）"
            :options="districtOptions"
            @update:value="onDistrictChange"
          />
        </div>
      </div>
    </NSpin>

    <!-- 选中行政区摘要与边界模式 -->
    <div
      style="
        background: var(--smk-surface-2);
        border: 1px solid var(--smk-border);
        border-radius: 10px;
        padding: 10px;
        display: flex;
        flex-direction: column;
        gap: 8px;
      "
    >
      <div style="display: flex; align-items: flex-start; justify-content: space-between; gap: 6px">
        <div style="min-width: 0">
          <div style="font-size: 12.5px; font-weight: 600; color: var(--smk-text)">
            {{ breadcrumb }}
          </div>
          <div class="smk-mono" style="font-size: 11px; color: var(--smk-text-3); margin-top: 2px">
            {{
              selectedItem.adcode === 'global'
                ? '全球 · WGS84'
                : `代码 ${selectedItem.adcode} · 自动对齐底图 (${mapStore.displayDatum})`
            }}
          </div>
        </div>
        <NTag size="tiny" :bordered="false" type="primary">
          {{ levelLabel(selectedItem.level) }}
        </NTag>
      </div>

      <div
        v-if="selectedItem.adcode !== 'global'"
        class="smk-seg-track"
        style="grid-template-columns: 1fr 1fr"
      >
        <button
          type="button"
          class="smk-seg-btn"
          :class="{ 'is-active': boundaryMode === 'admin' }"
          @click="boundaryMode = 'admin'"
        >
          精确行政边界
        </button>
        <button
          type="button"
          class="smk-seg-btn"
          :class="{ 'is-active': boundaryMode === 'bbox' }"
          @click="boundaryMode = 'bbox'"
        >
          外包矩形
        </button>
      </div>

      <div style="display: flex; gap: 6px">
        <NButton size="small" style="flex: 0 0 auto" @click="locateSelected">
          <template #icon><SmkIcon name="location" :size="13" /></template>
          定位
        </NButton>
        <NButton
          size="small"
          type="primary"
          style="flex: 1"
          :loading="applying"
          @click="applyAsDownloadArea"
        >
          <template #icon><SmkIcon name="check" :size="13" /></template>
          设为下载区域
        </NButton>
      </div>

      <div v-if="!props.compact" style="font-size: 11px; color: var(--smk-text-3); line-height: 1.4">
        单区域模式：设为下载区域将替换当前已选区域。
      </div>
    </div>

    <!-- 底部当前画布底图速览 -->
    <div
      v-if="!props.compact"
      style="
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 8px;
        padding-top: 8px;
        border-top: 1px solid var(--smk-border);
        font-size: 11.5px;
      "
    >
      <span
        style="
          color: var(--smk-text-3);
          overflow: hidden;
          text-overflow: ellipsis;
          white-space: nowrap;
        "
      >
        预览底图：
        <strong style="color: var(--smk-text); font-weight: 600">
          {{ mapStore.baseSource ? mapStore.baseSource.name : '无底图（空白画布）' }}
        </strong>
        <span
          v-if="mapStore.overlaySourceIds.length > 0"
          style="color: var(--smk-accent); font-weight: 600"
        >
          + {{ mapStore.overlaySourceIds.length }} 叠加
        </span>
      </span>
      <NButton text size="tiny" type="primary" @click="emit('switchTab', 'layers')">
        切换
      </NButton>
    </div>
  </div>
</template>

<style scoped>
.smk-preset-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 6px;
  height: 32px;
  border-radius: 8px;
  border: 1px solid var(--smk-border);
  background: var(--smk-surface);
  color: var(--smk-text-2);
  font-size: 12px;
  font-weight: 500;
  cursor: pointer;
  transition: all 0.15s ease;
}

.smk-preset-btn:hover {
  border-color: var(--smk-border-strong);
  color: var(--smk-text);
}

.smk-preset-btn.is-active {
  background: var(--smk-accent-soft);
  border-color: var(--smk-accent-border);
  color: var(--smk-accent);
  font-weight: 600;
}

.smk-cascade-row {
  display: grid;
  grid-template-columns: 70px 1fr;
  align-items: center;
  gap: 8px;
}

.smk-cascade-label {
  font-size: 11.5px;
  color: var(--smk-text-3);
  font-weight: 500;
  white-space: nowrap;
}

.smk-locked-field {
  height: 28px;
  padding: 0 10px;
  border-radius: 7px;
  background: var(--smk-surface-2);
  border: 1px solid var(--smk-border);
  font-size: 12px;
  color: var(--smk-text-2);
  display: flex;
  align-items: center;
  justify-content: space-between;
}

.smk-search-row {
  width: 100%;
  border: none;
  background: transparent;
  padding: 6px 8px;
  border-radius: 6px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  cursor: pointer;
  font-size: 12px;
  text-align: left;
}

.smk-search-row:hover {
  background: var(--smk-surface-2);
}
</style>
