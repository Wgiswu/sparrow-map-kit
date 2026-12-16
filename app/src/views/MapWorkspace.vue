<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { NAlert, NTooltip } from 'naive-ui'
import { useMapStore } from '@/stores/map'
import { areaToGeoJsonFeatures, type AreaItem } from '@/utils/area'
import SmkIcon from '@/components/common/SmkIcon.vue'
import CanvasSearchBar from '@/components/map/CanvasSearchBar.vue'
import SourcePicker from '@/components/map/SourcePicker.vue'
import DrawToolbar, { type DrawMode } from '@/components/map/DrawToolbar.vue'
import TaskConfigPanel from '@/components/map/TaskConfigPanel.vue'
import StatusBar from '@/components/map/StatusBar.vue'
import MapView from '@/components/map/MapView.vue'

defineOptions({ name: 'MapWorkspace' })

const mapStore = useMapStore()
const inspectorCollapsed = ref(false)
const layersPopoverOpen = ref(false)
const activeMode = ref<DrawMode>('static')
const gridWarning = ref('')
const mapRef = ref<InstanceType<typeof MapView> | null>(null)
const layerTriggerRef = ref<HTMLElement | null>(null)
const layerPopoverRef = ref<HTMLElement | null>(null)

const geojsonPreview = computed(() => {
  const features = mapStore.activeArea
    ? areaToGeoJsonFeatures(mapStore.activeArea, mapStore.displayDatum)
    : []
  return JSON.stringify({ type: 'FeatureCollection', features }, null, 2)
})

const baseLayerLabel = computed(() => mapStore.baseSource?.name ?? '无底图（纯矢量）')

const isImageryBase = computed(() => {
  const id = mapStore.baseSourceId ?? ''
  return id.includes('satellite') || id.includes('imagery') || id.includes('hybrid') || id.includes('img')
})

const overlaySummary = computed(() => {
  const count = mapStore.overlayLayers.length
  return count > 0 ? `+${count} 叠加图层` : '点击切换底图与叠加'
})

function toggleLayersPopover(): void {
  layersPopoverOpen.value = !layersPopoverOpen.value
}

function handleGlobalMouseDown(ev: MouseEvent): void {
  if (!layersPopoverOpen.value) return
  const target = ev.target as HTMLElement | null
  if (!target) return
  if (layerPopoverRef.value?.contains(target) || layerTriggerRef.value?.contains(target)) {
    return
  }
  // 忽略 Naive UI 通过 teleport 挂载到 body 的下拉框与凭据弹窗
  if (
    target.closest('.v-binder-follower-container') ||
    target.closest('.n-modal-container') ||
    target.closest('.n-base-select-menu')
  ) {
    return
  }
  layersPopoverOpen.value = false
}

function handleGlobalKeyDown(ev: KeyboardEvent): void {
  if (ev.key === 'Escape' && layersPopoverOpen.value) {
    layersPopoverOpen.value = false
  }
}

onMounted(() => {
  document.addEventListener('mousedown', handleGlobalMouseDown)
  document.addEventListener('keydown', handleGlobalKeyDown)
})

onBeforeUnmount(() => {
  document.removeEventListener('mousedown', handleGlobalMouseDown)
  document.removeEventListener('keydown', handleGlobalKeyDown)
})

function onZoomToArea(area: AreaItem): void {
  mapRef.value?.zoomToArea(area)
}

function onDeleteSelected(): void {
  mapRef.value?.deleteSelectedDrawFeatures()
}

function onResetView(): void {
  mapRef.value?.resetView()
}
</script>

<template>
  <div class="smk-studio-shell">
    <!-- 左侧全幅无遮挡交互地图画布（~75% 视口宽度） -->
    <section class="smk-map-stage">
      <MapView
        ref="mapRef"
        v-model:active-mode="activeMode"
        @tile-grid-warning="gridWarning = $event"
      />

      <!-- 左上：Apple Maps / Felt 风格悬浮搜索与快捷选区胶囊 -->
      <div class="smk-float-top-left">
        <CanvasSearchBar />
      </div>

      <!-- 侧栏收起后的右上展开入口（避让右上角紧凑版权图标） -->
      <button
        v-if="inspectorCollapsed"
        type="button"
        class="smk-hud-pill smk-expand-btn"
        aria-label="展开右侧配置面板"
        @click="inspectorCollapsed = false"
      >
        <SmkIcon name="panel-right" :size="14" />
        <span>下载配置</span>
      </button>

      <!-- 左下角点击弹出的「底图与叠加」浮层面板 -->
      <Transition name="smk-pop">
        <div
          v-if="layersPopoverOpen"
          ref="layerPopoverRef"
          class="smk-hud-card smk-layers-popover"
        >
          <div class="smk-popover-header">
            <div style="display: flex; align-items: center; gap: 7px">
              <SmkIcon name="layers" :size="14" style="color: var(--smk-accent)" />
              <span class="smk-popover-title">底图与叠加</span>
              <span v-if="mapStore.overlayLayers.length > 0" class="smk-tab-count smk-mono">
                {{ mapStore.overlayLayers.length }}
              </span>
            </div>
            <button
              type="button"
              class="smk-collapse-btn"
              aria-label="关闭底图与叠加面板"
              @click="layersPopoverOpen = false"
            >
              <SmkIcon name="x" :size="14" />
            </button>
          </div>

          <div class="smk-popover-scroll">
            <SourcePicker />
          </div>
        </div>
      </Transition>

      <!-- 左下：底图缩略图切换卡（点按原地向上弹出「底图与叠加」） -->
      <button
        ref="layerTriggerRef"
        type="button"
        class="smk-hud-card smk-layer-thumb-card"
        :class="{ 'is-active': layersPopoverOpen }"
        title="点击展开或收起底图与叠加面板"
        @click="toggleLayersPopover"
      >
        <span class="smk-thumb-preview" aria-hidden="true">
          <svg v-if="isImageryBase" viewBox="0 0 36 36" fill="none" class="smk-thumb-svg">
            <rect width="36" height="36" fill="#2d4034" />
            <path d="M0 24L11 15L21 20L36 8V36H0V24Z" fill="#465e4b" />
            <path d="M-2 14L14 22L38 14" stroke="rgba(255,255,255,0.48)" stroke-width="1.3" />
            <path d="M18 0L14 36" stroke="rgba(255,255,255,0.34)" stroke-width="1.1" />
            <rect
              x="10.5"
              y="10.5"
              width="15"
              height="15"
              rx="2"
              fill="rgba(37,99,235,0.22)"
              stroke="#60a5fa"
              stroke-width="1.4"
            />
          </svg>
          <svg v-else viewBox="0 0 36 36" fill="none" class="smk-thumb-svg">
            <rect width="36" height="36" fill="#e8efe5" />
            <path d="M0 22C7 17 13 24 21 18C27 14 31 11 36 13V36H0V22Z" fill="#d3e3cf" />
            <path d="M0 28C8 24 15 29 24 23C29 20 33 19 36 20" stroke="#9db99a" stroke-width="1" />
            <path d="M-2 12L14 20L38 11" stroke="#f6c768" stroke-width="1.5" />
            <path d="M19 0L15 36" stroke="#ffffff" stroke-width="1.3" />
            <rect
              x="10.5"
              y="10.5"
              width="15"
              height="15"
              rx="2"
              fill="rgba(37,99,235,0.12)"
              stroke="#2563eb"
              stroke-width="1.4"
            />
          </svg>
        </span>
        <span class="smk-thumb-meta">
          <span class="smk-thumb-title">底图：{{ baseLayerLabel }}</span>
          <span
            class="smk-thumb-sub smk-mono"
            :class="{ 'has-overlays': mapStore.overlayLayers.length > 0 }"
          >
            {{ overlaySummary }}
          </span>
        </span>
        <SmkIcon
          :name="layersPopoverOpen ? 'chevron-down' : 'chevron-up'"
          :size="13"
          style="color: var(--smk-text-3); margin-left: 2px"
        />
      </button>

      <!-- 底部居中：Figma 风格悬浮画布工具坞（内置复位按钮） -->
      <div class="smk-float-bottom-center">
        <DrawToolbar
          v-model:active-mode="activeMode"
          :geojson-preview="geojsonPreview"
          @delete-selected="onDeleteSelected"
          @reset-view="onResetView"
        />
      </div>

      <!-- 右下角：简洁经纬度与缩放级别胶囊 -->
      <div class="smk-float-bottom-right">
        <StatusBar />
      </div>

      <!-- 网格超阈值提示 -->
      <NAlert
        v-if="gridWarning"
        type="warning"
        size="small"
        style="
          position: absolute;
          bottom: 72px;
          left: 50%;
          transform: translateX(-50%);
          z-index: 22;
          box-shadow: var(--smk-shadow);
        "
      >
        {{ gridWarning }}
      </NAlert>
    </section>

    <!-- 右侧齐边停靠式精密下载配置栏（360px，专注下载工作流） -->
    <aside v-if="!inspectorCollapsed" class="smk-right-inspector">
      <div class="smk-inspector-header">
        <div style="display: flex; align-items: center; gap: 8px; min-width: 0">
          <span class="smk-inspector-title">下载配置</span>
          <span v-if="mapStore.activeArea" class="smk-tab-dot" title="已选定下载区域" />
        </div>

        <NTooltip trigger="hover" placement="left">
          <template #trigger>
            <button
              type="button"
              class="smk-collapse-btn"
              aria-label="收起右侧面板"
              @click="inspectorCollapsed = true"
            >
              <SmkIcon name="panel-right" :size="15" />
            </button>
          </template>
          收起侧栏（全屏浏览地图）
        </NTooltip>
      </div>

      <div class="smk-inspector-fill">
        <TaskConfigPanel @zoom-to-area="onZoomToArea" />
      </div>
    </aside>
  </div>
</template>

<style scoped>
.smk-studio-shell {
  width: 100%;
  height: 100%;
  display: flex;
  overflow: hidden;
  background: var(--smk-bg);
}

.smk-map-stage {
  flex: 1;
  min-width: 0;
  height: 100%;
  position: relative;
  overflow: hidden;
  background: var(--smk-map-bg);
}

.smk-float-top-left {
  position: absolute;
  top: 14px;
  left: 14px;
  z-index: 20;
}

.smk-expand-btn {
  position: absolute;
  top: 14px;
  right: 48px;
  z-index: 20;
  height: 34px;
  padding: 0 12px;
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
  font-weight: 600;
  color: var(--smk-accent-deep);
  cursor: pointer;
  transition: background-color 0.14s ease, transform 0.14s ease;
}

.smk-expand-btn:hover {
  background: var(--smk-surface);
  transform: translateY(-1px);
}

/* 左下角弹出式底图与叠加面板 */
.smk-layers-popover {
  position: absolute;
  left: 14px;
  bottom: 70px;
  width: 332px;
  max-height: min(560px, calc(100% - 140px));
  z-index: 26;
  display: flex;
  flex-direction: column;
  overflow: hidden;
  transform-origin: bottom left;
}

.smk-popover-header {
  height: 40px;
  padding: 0 10px 0 14px;
  border-bottom: 1px solid var(--smk-border);
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-shrink: 0;
}

.smk-popover-title {
  font-size: 12.5px;
  font-weight: 600;
  color: var(--smk-text);
}

.smk-popover-scroll {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 12px 14px 14px;
}

.smk-pop-enter-active,
.smk-pop-leave-active {
  transition:
    opacity 0.16s cubic-bezier(0.22, 1, 0.36, 1),
    transform 0.16s cubic-bezier(0.22, 1, 0.36, 1);
}

.smk-pop-enter-from,
.smk-pop-leave-to {
  opacity: 0;
  transform: translateY(8px) scale(0.98);
}

.smk-layer-thumb-card {
  position: absolute;
  left: 14px;
  bottom: 14px;
  z-index: 20;
  display: inline-flex;
  align-items: center;
  gap: 10px;
  padding: 6px 11px 6px 6px;
  cursor: pointer;
  text-align: left;
  transition:
    border-color 0.14s ease,
    transform 0.14s ease,
    background-color 0.14s ease;
}

.smk-layer-thumb-card:hover {
  background: var(--smk-surface);
  border-color: var(--smk-accent-border);
  transform: translateY(-1px);
}

.smk-layer-thumb-card.is-active {
  border-color: var(--smk-accent);
  box-shadow:
    var(--smk-shadow),
    0 0 0 2px rgba(37, 99, 235, 0.14);
}

.smk-thumb-preview {
  width: 36px;
  height: 36px;
  border-radius: 8px;
  overflow: hidden;
  border: 1px solid var(--smk-border-strong);
  flex-shrink: 0;
  display: block;
}

.smk-thumb-svg {
  width: 100%;
  height: 100%;
  display: block;
}

.smk-thumb-meta {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
  max-width: 158px;
}

.smk-thumb-title {
  font-size: 12px;
  font-weight: 600;
  color: var(--smk-text);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.smk-thumb-sub {
  font-size: 10.5px;
  color: var(--smk-text-3);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.smk-thumb-sub.has-overlays {
  color: var(--smk-accent);
  font-weight: 500;
}

.smk-float-bottom-center {
  position: absolute;
  bottom: 14px;
  left: 50%;
  transform: translateX(-50%);
  z-index: 20;
}

.smk-float-bottom-right {
  position: absolute;
  right: 14px;
  bottom: 14px;
  z-index: 20;
}

/* 右侧齐边停靠式精密检查器（360px，专注下载配置） */
.smk-right-inspector {
  width: 360px;
  flex-shrink: 0;
  height: 100%;
  background: var(--smk-surface);
  border-left: 1px solid var(--smk-border);
  display: flex;
  flex-direction: column;
  overflow: hidden;
  z-index: 25;
}

.smk-inspector-header {
  height: 44px;
  padding: 0 12px 0 16px;
  border-bottom: 1px solid var(--smk-border);
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  flex-shrink: 0;
}

.smk-inspector-title {
  font-size: 13px;
  font-weight: 600;
  color: var(--smk-text);
  letter-spacing: -0.01em;
}

.smk-inspector-fill {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: hidden;
}

.smk-collapse-btn {
  width: 28px;
  height: 28px;
  border-radius: 7px;
  border: none;
  background: transparent;
  color: var(--smk-text-2);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  flex-shrink: 0;
  transition: color 0.14s ease, background-color 0.14s ease;
}

.smk-collapse-btn:hover {
  color: var(--smk-text);
  background: var(--smk-surface-2);
}

.smk-tab-dot {
  width: 6px;
  height: 6px;
  border-radius: 999px;
  background: var(--smk-accent);
  flex-shrink: 0;
}

.smk-tab-count {
  min-width: 16px;
  height: 16px;
  padding: 0 4px;
  border-radius: 999px;
  background: var(--smk-accent-pill);
  color: var(--smk-accent-pill-text);
  font-size: 10px;
  font-weight: 600;
  display: inline-flex;
  align-items: center;
  justify-content: center;
}
</style>
