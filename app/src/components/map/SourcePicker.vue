<script setup lang="ts">
import { computed, ref } from 'vue'
import {
  NButton,
  NInput,
  NModal,
  NSelect,
  NSlider,
  NSpace,
  NSwitch,
  NTag,
  NText,
  NTooltip,
} from 'naive-ui'
import { useSourcesStore } from '@/stores/sources'
import { useMapStore } from '@/stores/map'
import { setCredential } from '@/api/settings'
import { notifyError, notifySuccess } from '@/api/error'
import type { SourceInfo } from '@/api/types'
import { hasDatumMismatch, isTransparentOverlaySource } from '@/utils/layers'
import SmkIcon from '@/components/common/SmkIcon.vue'

const sourcesStore = useSourcesStore()
const mapStore = useMapStore()

const search = ref('')
const comparePickerId = ref<string | null>(null)
const credModalOpen = ref(false)
const credName = ref('')
const credSecret = ref('')
const pendingOverlaySourceId = ref<string | null>(null)

const filteredSources = computed(() => {
  const q = search.value.trim().toLowerCase()
  return sourcesStore.enabledSources.filter(
    (s) =>
      !q ||
      s.name.toLowerCase().includes(q) ||
      s.id.toLowerCase().includes(q) ||
      s.group.toLowerCase().includes(q),
  )
})

const baseCandidates = computed(() => {
  const list = filteredSources.value.filter((s) => !isTransparentOverlaySource(s))
  return [...list].sort((a, b) => Number(b.favorite) - Number(a.favorite))
})

const transparentOverlayCandidates = computed(() => {
  const baseDatum = mapStore.baseSource?.datum
  const list = filteredSources.value.filter(isTransparentOverlaySource)
  return [...list].sort((a, b) => {
    // 优先排：不需要缺失凭据的 > 与当前底图基准对齐的
    const aCredPenalty = a.needsCredential && !a.hasCredential ? 1 : 0
    const bCredPenalty = b.needsCredential && !b.hasCredential ? 1 : 0
    if (aCredPenalty !== bCredPenalty) return aCredPenalty - bCredPenalty

    const aMismatch = hasDatumMismatch(baseDatum, a.datum) ? 1 : 0
    const bMismatch = hasDatumMismatch(baseDatum, b.datum) ? 1 : 0
    if (aMismatch !== bMismatch) return aMismatch - bMismatch

    return Number(b.favorite) - Number(a.favorite)
  })
})

const compareSourceOptions = computed(() => {
  const activeOverlayIds = new Set(mapStore.overlayLayers.map((l) => l.sourceId))
  return sourcesStore.enabledSources
    .filter(
      (s) =>
        !isTransparentOverlaySource(s) &&
        s.id !== mapStore.baseSourceId &&
        !activeOverlayIds.has(s.id),
    )
    .map((s) => ({
      label: `${s.name} (${s.datum})`,
      value: s.id,
    }))
})

const activeOverlayDetails = computed(() =>
  mapStore.overlayLayers.map((layer) => ({
    layer,
    source: sourcesStore.findById(layer.sourceId),
  })),
)

function isOverlayEnabled(id: string): boolean {
  return mapStore.overlayLayers.some((l) => l.sourceId === id)
}

function handleToggleTransparentOverlay(src: SourceInfo, checked: boolean): void {
  if (checked && src.needsCredential && !src.hasCredential && src.credentialName) {
    pendingOverlaySourceId.value = src.id
    openCred(src.credentialName)
    return
  }
  mapStore.toggleOverlay(src.id, checked, 1)
}

function onAddCompareOverlay(id: string | null): void {
  if (!id) return
  const src = sourcesStore.findById(id)
  if (src && src.needsCredential && !src.hasCredential && src.credentialName) {
    pendingOverlaySourceId.value = src.id
    openCred(src.credentialName)
    comparePickerId.value = null
    return
  }
  // 不透明底图作为叠加对比层时，默认给 60% 透明度，避免直接糊死下层底图
  mapStore.toggleOverlay(id, true, 0.6)
  comparePickerId.value = null
}

function openCred(name: string): void {
  credName.value = name
  credSecret.value = ''
  credModalOpen.value = true
}

async function saveCred(): Promise<void> {
  try {
    await setCredential(credName.value, credSecret.value)
    credModalOpen.value = false
    notifySuccess(`凭据 ${credName.value} 已保存`)
    await sourcesStore.refresh()
    if (pendingOverlaySourceId.value) {
      const target = sourcesStore.findById(pendingOverlaySourceId.value)
      if (target) {
        mapStore.toggleOverlay(target.id, true, isTransparentOverlaySource(target) ? 1 : 0.6)
      }
      pendingOverlaySourceId.value = null
    }
  } catch (e) {
    notifyError(e)
  }
}
</script>

<template>
  <div style="display: flex; flex-direction: column; gap: 12px">
    <NInput v-model:value="search" size="small" placeholder="搜索底图或透明叠加层…" clearable>
      <template #prefix>
        <SmkIcon name="search" :size="14" style="color: var(--smk-text-3)" />
      </template>
    </NInput>

    <!-- 已启用的叠加图层栈（实时透明度 / 显隐 / 排序控制） -->
    <div
      v-if="activeOverlayDetails.length > 0"
      style="
        padding: 8px 9px;
        border-radius: 9px;
        background: var(--smk-accent-soft);
        border: 1px solid var(--smk-accent-border);
        display: flex;
        flex-direction: column;
        gap: 7px;
      "
    >
      <div class="smk-section-head" style="margin-bottom: 0; color: var(--smk-text)">
        <span style="display: inline-flex; align-items: center; gap: 5px">
          <SmkIcon name="layers" :size="13" style="color: var(--smk-accent)" />
          <span>当前叠加（{{ activeOverlayDetails.length }} 层）</span>
        </span>
        <NButton text size="tiny" type="error" @click="mapStore.clearOverlays()">
          清空叠加
        </NButton>
      </div>

      <div
        v-for="({ layer, source }, idx) in activeOverlayDetails"
        :key="layer.sourceId"
        class="smk-active-overlay-card"
      >
        <div style="display: flex; align-items: center; justify-content: space-between; gap: 6px">
          <div style="display: flex; align-items: center; gap: 5px; min-width: 0; flex: 1">
            <span
              style="
                overflow: hidden;
                text-overflow: ellipsis;
                white-space: nowrap;
                font-size: 12px;
                font-weight: 600;
                color: var(--smk-text);
              "
              :style="{ opacity: layer.visible ? 1 : 0.45 }"
            >
              {{ source?.name ?? layer.sourceId }}
            </span>
            <NTag v-if="source" size="tiny" :bordered="false" class="smk-mono">
              {{ source.datum }}
            </NTag>
            <NTooltip
              v-if="source && hasDatumMismatch(mapStore.baseSource?.datum, source.datum)"
              trigger="hover"
            >
              <template #trigger>
                <span style="color: var(--smk-amber); display: inline-flex; cursor: help">
                  <SmkIcon name="warning" :size="13" />
                </span>
              </template>
              与当前底图基准不同（{{ mapStore.baseSource?.datum }} vs {{ source.datum }}），国内区域可能偏移约 300–500m
            </NTooltip>
            <NTooltip
              v-if="source && source.needsCredential && !source.hasCredential && source.credentialName"
              trigger="hover"
            >
              <template #trigger>
                <NButton text size="tiny" type="warning" @click="openCred(source.credentialName)">
                  <SmkIcon name="key" :size="13" />
                </NButton>
              </template>
              缺少凭据，点击配置 ({{ source.credentialName }})
            </NTooltip>
          </div>

          <div style="display: inline-flex; align-items: center; gap: 2px; flex-shrink: 0">
            <NTooltip trigger="hover">
              <template #trigger>
                <button
                  type="button"
                  class="smk-mini-icon-btn"
                  :aria-label="layer.visible ? '隐藏该叠加层' : '显示该叠加层'"
                  @click="mapStore.setOverlayVisible(layer.sourceId, !layer.visible)"
                >
                  <SmkIcon :name="layer.visible ? 'eye' : 'eye-off'" :size="13" />
                </button>
              </template>
              {{ layer.visible ? '暂时隐藏' : '恢复显示' }}
            </NTooltip>
            <button
              v-if="activeOverlayDetails.length > 1"
              type="button"
              class="smk-mini-icon-btn"
              :disabled="idx === 0"
              aria-label="上移一层"
              title="上移（显示在上层）"
              @click="mapStore.moveOverlay(layer.sourceId, -1)"
            >
              <SmkIcon name="chevron-up" :size="13" />
            </button>
            <button
              v-if="activeOverlayDetails.length > 1"
              type="button"
              class="smk-mini-icon-btn"
              :disabled="idx === activeOverlayDetails.length - 1"
              aria-label="下移一层"
              title="下移（显示在下层）"
              @click="mapStore.moveOverlay(layer.sourceId, 1)"
            >
              <SmkIcon name="chevron-down" :size="13" />
            </button>
            <button
              type="button"
              class="smk-mini-icon-btn is-danger"
              aria-label="移除叠加层"
              title="移除"
              @click="mapStore.toggleOverlay(layer.sourceId, false)"
            >
              <SmkIcon name="x" :size="13" />
            </button>
          </div>
        </div>

        <div style="display: flex; align-items: center; gap: 8px; margin-top: 5px">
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
            @update:value="(v: number) => mapStore.setOverlayOpacity(layer.sourceId, v / 100)"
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

    <!-- 透明叠加层（路网 / 边界 / 注记） -->
    <div>
      <div class="smk-section-head">
        <span>透明叠加层（注记 / 边界 / 路网）</span>
        <NTag size="tiny" :bordered="false" type="info">可多选</NTag>
      </div>

      <div style="display: flex; flex-direction: column; gap: 4px">
        <div
          v-for="s in transparentOverlayCandidates"
          :key="s.id"
          class="smk-overlay-row"
          :class="{ 'is-active': isOverlayEnabled(s.id) }"
        >
          <div style="display: flex; align-items: center; gap: 5px; min-width: 0; flex: 1">
            <span
              style="
                overflow: hidden;
                text-overflow: ellipsis;
                white-space: nowrap;
                font-size: 12px;
                color: var(--smk-text);
              "
              :title="s.name"
            >
              {{ s.name }}
            </span>
          </div>

          <NSpace align="center" :size="4" :wrap="false">
            <NTag size="tiny" :bordered="false" class="smk-mono">{{ s.datum }}</NTag>
            <NTooltip
              v-if="mapStore.baseSource && hasDatumMismatch(mapStore.baseSource.datum, s.datum)"
              trigger="hover"
            >
              <template #trigger>
                <span style="color: var(--smk-amber); display: inline-flex; cursor: help">
                  <SmkIcon name="warning" :size="13" />
                </span>
              </template>
              基准与当前底图不同（{{ mapStore.baseSource.datum }} vs {{ s.datum }}），国内可能偏移约 300–500m
            </NTooltip>
            <NTooltip
              v-else-if="mapStore.baseSource"
              trigger="hover"
            >
              <template #trigger>
                <NTag size="tiny" :bordered="false" type="success">对齐</NTag>
              </template>
              与当前底图坐标基准一致，无偏移
            </NTooltip>
            <NTooltip
              v-if="s.needsCredential && !s.hasCredential && s.credentialName"
              trigger="hover"
            >
              <template #trigger>
                <NButton text size="tiny" type="warning" @click="openCred(s.credentialName)">
                  <SmkIcon name="key" :size="13" />
                </NButton>
              </template>
              点击配置凭据 ({{ s.credentialName }})
            </NTooltip>
            <NSwitch
              size="small"
              :value="isOverlayEnabled(s.id)"
              @update:value="(v) => handleToggleTransparentOverlay(s, v)"
            />
          </NSpace>
        </div>
      </div>

      <!-- 进阶：叠加任意其他底图进行半透明对比 -->
      <div style="margin-top: 6px">
        <NSelect
          v-model:value="comparePickerId"
          size="small"
          filterable
          clearable
          placeholder="+ 叠加任意其他图源（默认 60% 透明对比）"
          :options="compareSourceOptions"
          @update:value="onAddCompareOverlay"
        />
      </div>
    </div>

    <!-- 预览底图（单选，再次点击可取消） -->
    <div style="padding-top: 8px; border-top: 1px solid var(--smk-border)">
      <div class="smk-section-head">
        <span>预览底图（点击已选项可取消）</span>
        <span class="smk-mono">{{ baseCandidates.length }}</span>
      </div>

      <!-- 无底图 / 空白画布快捷切换 -->
      <button
        type="button"
        class="smk-layer-row"
        style="margin-bottom: 5px"
        :class="{ 'is-active': mapStore.baseSourceId === null }"
        @click="mapStore.setBaseSource(null)"
      >
        <div style="display: flex; align-items: center; gap: 8px; min-width: 0">
          <span class="smk-radio-dot" :class="{ 'is-checked': mapStore.baseSourceId === null }" />
          <SmkIcon name="square-dashed" :size="14" style="color: var(--smk-text-3)" />
          <div style="min-width: 0; text-align: left">
            <div style="font-size: 12px; font-weight: 600; color: var(--smk-text)">
              无底图 / 空白画布
            </div>
            <div style="font-size: 10.5px; color: var(--smk-text-3)">
              不加载在线底图，纯矢量边界选区
            </div>
          </div>
        </div>
        <NTag v-if="mapStore.baseSourceId === null" size="tiny" type="primary" :bordered="false">
          当前
        </NTag>
      </button>

      <div
        v-if="baseCandidates.length === 0"
        style="padding: 10px 4px; font-size: 11.5px; color: var(--smk-text-3); text-align: center"
      >
        未匹配到底图图源
      </div>

      <div v-else style="display: flex; flex-direction: column; gap: 4px">
        <div
          v-for="s in baseCandidates"
          :key="s.id"
          class="smk-layer-row"
          :class="{ 'is-active': mapStore.baseSourceId === s.id }"
          @click="mapStore.toggleBaseSource(s.id)"
        >
          <div style="display: flex; align-items: center; gap: 7px; min-width: 0; flex: 1">
            <span class="smk-radio-dot" :class="{ 'is-checked': mapStore.baseSourceId === s.id }" />
            <span
              style="
                overflow: hidden;
                text-overflow: ellipsis;
                white-space: nowrap;
                font-size: 12px;
                font-weight: 500;
                color: var(--smk-text);
              "
              :title="s.name"
            >
              {{ s.name }}
            </span>
          </div>

          <NSpace align="center" :size="4" :wrap="false" @click.stop>
            <NTag size="tiny" :bordered="false" class="smk-mono">{{ s.datum }}</NTag>
            <NTooltip v-if="s.notice" trigger="hover">
              <template #trigger>
                <span style="color: var(--smk-amber); display: inline-flex; cursor: help">
                  <SmkIcon name="warning" :size="13" />
                </span>
              </template>
              {{ s.notice }}
            </NTooltip>
            <NTooltip
              v-if="s.needsCredential && !s.hasCredential && s.credentialName"
              trigger="hover"
            >
              <template #trigger>
                <NButton text size="tiny" type="warning" @click="openCred(s.credentialName)">
                  <SmkIcon name="key" :size="13" />
                </NButton>
              </template>
              点击配置凭据 ({{ s.credentialName }})
            </NTooltip>
            <NButton
              text
              size="tiny"
              :style="{ color: s.favorite ? '#D97706' : 'var(--smk-text-3)' }"
              @click="sourcesStore.toggleFavorite(s.id, !s.favorite)"
            >
              <SmkIcon :name="s.favorite ? 'star-filled' : 'star'" :size="13" />
            </NButton>
          </NSpace>
        </div>
      </div>
    </div>

    <NModal v-model:show="credModalOpen" preset="dialog" :title="`设置凭据: ${credName}`">
      <NSpace vertical>
        <NText depth="3">此图源需要配置 {{ credName }} 凭据（将安全存入 Windows 凭据管理器）。</NText>
        <NInput
          v-model:value="credSecret"
          type="password"
          show-password-on="click"
          placeholder="请输入 API Key"
        />
      </NSpace>
      <template #action>
        <NButton
          @click="
            () => {
              credModalOpen = false
              pendingOverlaySourceId = null
            }
          "
        >
          取消
        </NButton>
        <NButton type="primary" @click="saveCred">保存</NButton>
      </template>
    </NModal>
  </div>
</template>

<style scoped>
.smk-section-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  font-size: 11.5px;
  font-weight: 600;
  color: var(--smk-text-3);
  margin-bottom: 6px;
}

.smk-layer-row {
  width: 100%;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 7px 9px;
  border-radius: 8px;
  border: 1px solid var(--smk-border);
  background: var(--smk-surface);
  cursor: pointer;
  transition: all 0.15s ease;
}

.smk-layer-row:hover {
  border-color: var(--smk-border-strong);
  background: var(--smk-surface-2);
}

.smk-layer-row.is-active {
  background: var(--smk-accent-soft);
  border-color: var(--smk-accent-border);
}

.smk-overlay-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  padding: 6px 8px;
  border-radius: 8px;
  background: var(--smk-surface);
  border: 1px solid var(--smk-border);
  transition: border-color 0.15s ease, background-color 0.15s ease;
}

.smk-overlay-row.is-active {
  border-color: var(--smk-accent-border);
  background: var(--smk-accent-soft);
}

.smk-active-overlay-card {
  padding: 7px 8px;
  border-radius: 8px;
  background: var(--smk-surface);
  border: 1px solid var(--smk-border);
}

.smk-mini-icon-btn {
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

.smk-mini-icon-btn:hover:not(:disabled) {
  background: var(--smk-surface-2);
  color: var(--smk-text);
}

.smk-mini-icon-btn:disabled {
  opacity: 0.35;
  cursor: not-allowed;
}

.smk-mini-icon-btn.is-danger:hover {
  background: var(--smk-crimson-soft);
  color: var(--smk-crimson);
}

.smk-radio-dot {
  width: 13px;
  height: 13px;
  border-radius: 999px;
  border: 1.5px solid var(--smk-border-strong);
  flex-shrink: 0;
  position: relative;
}

.smk-radio-dot.is-checked {
  border-color: var(--smk-accent);
  background: var(--smk-accent);
  box-shadow: inset 0 0 0 2.5px var(--smk-surface);
}
</style>
