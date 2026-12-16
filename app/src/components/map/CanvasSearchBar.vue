<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { NTag } from 'naive-ui'
import { isTauriRuntime } from '@/api/invoke'
import { getRegionBoundary, getRegionChildren } from '@/api/tasks'
import { notifyError, notifySuccess } from '@/api/error'
import type { RegionItem } from '@/api/types'
import {
  CHINA_REGION,
  GLOBAL_REGION,
  allFallbackRegions,
  buildBboxAreaSpec,
  buildGlobalAreaSpec,
} from '@/data/chinaRegions'
import { useMapStore } from '@/stores/map'
import SmkIcon from '@/components/common/SmkIcon.vue'

const mapStore = useMapStore()

const query = ref('')
const focused = ref(false)
const applying = ref(false)
const knownRegions = ref<Map<string, RegionItem>>(new Map())

function indexRegions(list: RegionItem[]): void {
  const next = new Map(knownRegions.value)
  for (const item of list) {
    next.set(item.adcode, item)
  }
  knownRegions.value = next
}

onMounted(async () => {
  indexRegions(allFallbackRegions())
  if (!isTauriRuntime()) return
  try {
    const provs = await getRegionChildren('100000')
    if (provs.length > 0) indexRegions(provs)
  } catch {
    // 离线回退
  }
})

const matches = computed<RegionItem[]>(() => {
  const q = query.value.trim().toLowerCase()
  if (!q) return []
  return Array.from(knownRegions.value.values())
    .filter(
      (item) =>
        item.name.toLowerCase().includes(q) || item.adcode.toLowerCase().includes(q),
    )
    .slice(0, 8)
})

const activeLabel = computed(() => mapStore.activeArea?.label ?? '')
const isGlobalActive = computed(() => activeLabel.value.includes('全球'))
const isChinaActive = computed(
  () => activeLabel.value.includes('中国') || activeLabel.value.includes('中华人民共和国'),
)

function levelLabel(level: string): string {
  switch (level) {
    case 'global':
      return '全球'
    case 'country':
      return '国家'
    case 'province':
      return '省级'
    case 'city':
      return '地市'
    case 'district':
      return '区县'
    default:
      return level
  }
}

async function applyRegion(item: RegionItem): Promise<void> {
  if (applying.value) return
  applying.value = true
  try {
    let spec
    if (item.adcode === 'global') {
      spec = buildGlobalAreaSpec()
    } else if (isTauriRuntime()) {
      try {
        spec = await getRegionBoundary(item.adcode, false)
      } catch {
        spec = buildBboxAreaSpec(item, '（离线外包框）')
      }
    } else {
      spec = buildBboxAreaSpec(item)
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
    query.value = ''
    focused.value = false
    notifySuccess(`已设为下载区域：${spec.label ?? item.name}`)
  } catch (e) {
    notifyError(e)
  } finally {
    applying.value = false
  }
}

function handleBlur(): void {
  setTimeout(() => {
    focused.value = false
  }, 160)
}
</script>

<template>
  <div class="smk-canvas-search-wrap">
    <div class="smk-hud-pill smk-canvas-search" :class="{ 'is-focused': focused }">
      <SmkIcon name="search" :size="15" style="color: var(--smk-text-3)" />
      <input
        v-model="query"
        type="text"
        class="smk-canvas-search-input"
        placeholder="搜索中国省市区或编码…"
        @focus="focused = true"
        @blur="handleBlur"
        @keydown.enter.prevent="matches[0] && applyRegion(matches[0])"
      />
      <button
        v-if="query"
        type="button"
        class="smk-search-clear"
        aria-label="清空搜索"
        @mousedown.prevent="query = ''"
      >
        <SmkIcon name="x" :size="13" />
      </button>

      <span class="smk-search-sep" />

      <button
        type="button"
        class="smk-search-chip"
        :class="{ 'is-active': isGlobalActive }"
        :disabled="applying"
        @click="applyRegion(GLOBAL_REGION)"
      >
        全球
      </button>
      <button
        type="button"
        class="smk-search-chip"
        :class="{ 'is-active': isChinaActive }"
        :disabled="applying"
        @click="applyRegion(CHINA_REGION)"
      >
        中国
      </button>
    </div>

    <div v-if="focused && matches.length > 0" class="smk-hud-card smk-search-dropdown">
      <button
        v-for="item in matches"
        :key="item.adcode"
        type="button"
        class="smk-search-item"
        @mousedown.prevent="applyRegion(item)"
      >
        <span class="smk-search-item-name">{{ item.name }}</span>
        <span class="smk-search-item-meta">
          <span class="smk-mono">{{ item.adcode }}</span>
          <NTag size="tiny" :bordered="false">{{ levelLabel(item.level) }}</NTag>
        </span>
      </button>
    </div>
  </div>
</template>

<style scoped>
.smk-canvas-search-wrap {
  position: relative;
}

.smk-canvas-search {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 40px;
  padding: 0 7px 0 13px;
  transition: border-color 0.15s ease, box-shadow 0.15s ease;
}

.smk-canvas-search.is-focused {
  border-color: var(--smk-accent);
  box-shadow:
    var(--smk-shadow),
    0 0 0 3px rgba(37, 99, 235, 0.14);
}

.smk-canvas-search-input {
  width: 205px;
  border: none;
  outline: none;
  background: transparent;
  font-size: 12.5px;
  color: var(--smk-text);
  font-family: inherit;
}

.smk-canvas-search-input::placeholder {
  color: var(--smk-text-3);
}

.smk-search-clear {
  width: 20px;
  height: 20px;
  border: none;
  border-radius: 999px;
  background: var(--smk-surface-2);
  color: var(--smk-text-3);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
}

.smk-search-clear:hover {
  color: var(--smk-text);
}

.smk-search-sep {
  width: 1px;
  height: 16px;
  background: var(--smk-border-strong);
  margin: 0 2px;
  flex-shrink: 0;
}

.smk-search-chip {
  height: 26px;
  padding: 0 10px;
  border: none;
  border-radius: 999px;
  background: var(--smk-surface-2);
  color: var(--smk-text-2);
  font-size: 12px;
  font-weight: 500;
  cursor: pointer;
  white-space: nowrap;
  transition: background-color 0.14s ease, color 0.14s ease;
}

.smk-search-chip:hover:not(:disabled) {
  background: var(--smk-surface-hover);
  color: var(--smk-text);
}

.smk-search-chip.is-active {
  background: var(--smk-accent-pill);
  color: var(--smk-accent-pill-text);
  font-weight: 600;
}

.smk-search-dropdown {
  position: absolute;
  top: calc(100% + 6px);
  left: 0;
  width: 310px;
  padding: 5px;
  display: flex;
  flex-direction: column;
  gap: 2px;
  z-index: 30;
}

.smk-search-item {
  width: 100%;
  border: none;
  background: transparent;
  padding: 7px 9px;
  border-radius: 7px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  cursor: pointer;
  text-align: left;
  transition: background-color 0.12s ease;
}

.smk-search-item:hover {
  background: var(--smk-surface-2);
}

.smk-search-item-name {
  font-size: 12.5px;
  font-weight: 500;
  color: var(--smk-text);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.smk-search-item-meta {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 11px;
  color: var(--smk-text-3);
  flex-shrink: 0;
}
</style>
