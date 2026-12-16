<script setup lang="ts">
import { computed } from 'vue'
import { NButton, NInput, NInputNumber, NSwitch, NTag, NText } from 'naive-ui'
import { useMapStore } from '@/stores/map'
import { computeAreaBbox, convertBbox, countVertices, type AreaItem } from '@/utils/area'
import SmkIcon from '@/components/common/SmkIcon.vue'

const emit = defineEmits<{
  zoomTo: [area: AreaItem]
  switchTab: [tab: 'layers' | 'regions' | 'area']
}>()

const mapStore = useMapStore()

const area = computed(() => mapStore.activeArea)

const bboxText = computed(() => {
  if (!area.value) return ''
  const raw = computeAreaBbox(area.value.geometry)
  if (!raw) return '--'
  const b = convertBbox(raw, area.value.datum, mapStore.displayDatum)
  return `${b[0].toFixed(3)}, ${b[1].toFixed(3)} → ${b[2].toFixed(3)}, ${b[3].toFixed(3)}`
})
</script>

<template>
  <div>
    <!-- 空状态 -->
    <div
      v-if="!area"
      style="
        padding: 18px 12px;
        border: 1px dashed var(--smk-border-strong);
        border-radius: 10px;
        text-align: center;
        display: flex;
        flex-direction: column;
        align-items: center;
        gap: 10px;
      "
    >
      <div class="smk-icon-chip is-accent">
        <SmkIcon name="polygon" :size="18" />
      </div>
      <div>
        <div style="font-size: 12.5px; font-weight: 600; color: var(--smk-text)">
          尚未指定下载区域
        </div>
        <NText depth="3" style="font-size: 11.5px; display: block; margin-top: 3px">
          使用「快捷选区」选择全球或中国省市区，或在画布顶部工具条框选 / 导入 GeoJSON、KML、SHP。
        </NText>
      </div>
      <NButton size="small" type="primary" secondary @click="emit('switchTab', 'regions')">
        <template #icon><SmkIcon name="pin" :size="13" /></template>
        打开快捷选区
      </NButton>
    </div>

    <!-- 单区域详情卡 -->
    <div
      v-else
      style="
        background: var(--smk-surface);
        border: 1px solid var(--smk-accent-border);
        border-radius: 10px;
        padding: 11px;
        display: flex;
        flex-direction: column;
        gap: 10px;
      "
    >
      <div style="display: flex; align-items: center; justify-content: space-between; gap: 6px">
        <span
          style="
            display: inline-flex;
            align-items: center;
            gap: 6px;
            font-size: 11.5px;
            font-weight: 600;
            color: var(--smk-accent);
          "
        >
          <span
            style="
              width: 7px;
              height: 7px;
              border-radius: 999px;
              background: var(--smk-accent);
            "
          />
          当前唯一下载区域
        </span>
        <NTag size="tiny" :bordered="false" class="smk-mono">{{ area.datum }}</NTag>
      </div>

      <div>
        <div style="font-size: 11px; color: var(--smk-text-3); margin-bottom: 4px">区域名称</div>
        <NInput v-model:value="area.label" size="small" placeholder="输入区域标签" />
      </div>

      <div
        style="
          display: grid;
          grid-template-columns: 1fr 1fr;
          gap: 6px;
        "
      >
        <div
          style="
            padding: 7px 9px;
            border-radius: 8px;
            background: var(--smk-surface-2);
          "
        >
          <div style="font-size: 10.5px; color: var(--smk-text-3)">多边形 / 顶点</div>
          <div class="smk-mono" style="font-size: 12.5px; font-weight: 600; margin-top: 2px">
            {{ area.geometry.polygons.length }} 面 · {{ countVertices(area.geometry) }} 点
          </div>
        </div>
        <div
          style="
            padding: 7px 9px;
            border-radius: 8px;
            background: var(--smk-surface-2);
            display: flex;
            align-items: center;
            justify-content: space-between;
          "
        >
          <div>
            <div style="font-size: 10.5px; color: var(--smk-text-3)">画布显隐</div>
            <div style="font-size: 12px; font-weight: 600; margin-top: 2px">
              {{ area.visible ? '显示' : '隐藏' }}
            </div>
          </div>
          <NSwitch v-model:value="area.visible" size="small" />
        </div>
      </div>

      <div style="display: flex; align-items: center; justify-content: space-between; gap: 10px">
        <div>
          <div style="font-size: 12px; font-weight: 500; color: var(--smk-text)">外扩瓦片圈数</div>
          <div style="font-size: 10.5px; color: var(--smk-text-3)">范围 0 – 8 圈（防裁切边缘）</div>
        </div>
        <NInputNumber
          v-model:value="area.bufferTiles"
          size="small"
          :min="0"
          :max="8"
          style="width: 92px"
        />
      </div>

      <div
        style="
          padding: 6px 8px;
          border-radius: 7px;
          background: var(--smk-surface-2);
          font-size: 10.5px;
          color: var(--smk-text-3);
        "
      >
        <div>外包经纬度范围</div>
        <div class="smk-mono" style="color: var(--smk-text-2); margin-top: 2px">
          {{ bboxText }}
        </div>
      </div>

      <div style="display: flex; gap: 6px">
        <NButton size="small" style="flex: 1" @click="emit('zoomTo', area)">
          <template #icon><SmkIcon name="location" :size="13" /></template>
          定位区域
        </NButton>
        <NButton size="small" secondary type="error" @click="mapStore.clearArea()">
          <template #icon><SmkIcon name="trash" :size="13" /></template>
          清除区域
        </NButton>
      </div>
    </div>
  </div>
</template>
