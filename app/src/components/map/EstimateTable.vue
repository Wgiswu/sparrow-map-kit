<script setup lang="ts">
import { computed, ref } from 'vue'
import { NAlert, NSpin } from 'naive-ui'
import type { EstimateResult, SourceInfo, TileOutputFormat } from '@/api/types'
import { computeDisplayEstimate } from '@/utils/estimate'
import { formatBytes, formatCount, formatDuration } from '@/utils/format'
import SmkIcon from '@/components/common/SmkIcon.vue'

const props = defineProps<{
  estimate: EstimateResult | null
  source?: SourceInfo
  outputFormat: TileOutputFormat
  jpegQuality: number
  loading: boolean
  sampling: boolean
  sourceCount?: number
  hasArea: boolean
}>()

const showDetails = ref(false)

const display = computed(() =>
  props.estimate
    ? computeDisplayEstimate(props.estimate, props.source, props.outputFormat, props.jpegQuality)
    : null,
)
</script>

<template>
  <NSpin :show="loading || sampling" size="small">
    <div v-if="display" style="display: flex; flex-direction: column; gap: 8px">
      <!-- Stitch 建筑感 3 栏指标卡（左对齐数字，1px 细竖线分隔） -->
      <div class="smk-est-card">
        <div class="smk-est-col">
          <div class="smk-est-lbl">单源瓦片</div>
          <div class="smk-est-val smk-mono">{{ formatCount(display.totalTiles) }}</div>
        </div>
        <div class="smk-est-col smk-est-col-div">
          <div class="smk-est-lbl">预计体积</div>
          <div class="smk-est-val smk-mono">
            {{ display.isSampled ? formatBytes(display.estBytes) : `约 ${formatBytes(display.estBytes)}` }}
          </div>
        </div>
        <div class="smk-est-col smk-est-col-div">
          <div class="smk-est-lbl">预计耗时</div>
          <div class="smk-est-val smk-mono">
            {{
              display.isSampled
                ? formatDuration(display.estSecs)
                : `约 ${formatDuration(display.estSecs)}`
            }}
          </div>
        </div>
      </div>

      <!-- 极简明细展开条 -->
      <button type="button" class="smk-levels-toggle" @click="showDetails = !showDetails">
        <span>
          {{ display.rows.length }} 级明细
          <span v-if="display.isSampled" class="smk-sampled-tag smk-mono">
            · 实测 {{ Math.max(1, Math.round(display.estRateTilesPerSec)) }} 瓦片/s
          </span>
        </span>
        <SmkIcon :name="showDetails ? 'chevron-up' : 'chevron-down'" :size="14" />
      </button>

      <div v-if="showDetails" class="smk-levels-list smk-mono">
        <div v-for="row in display.rows" :key="row.z" class="smk-level-row">
          <span class="smk-level-z">z{{ row.z }}</span>
          <span class="smk-level-stat">
            {{ formatCount(row.tiles) }} 瓦片 ·
            {{ row.sampled ? formatBytes(row.bytes) : `约 ${formatBytes(row.bytes)}` }}
          </span>
        </div>
      </div>

      <NAlert v-for="(w, i) in display.warnings" :key="i" type="warning" size="small">
        {{ w }}
      </NAlert>
    </div>

    <div v-else class="smk-est-empty">
      {{
        hasArea
          ? '请先至少保留 1 个下载图源以计算瓦片覆盖。'
          : '选定区域后将自动计算瓦片数、体积与预计耗时。'
      }}
    </div>
  </NSpin>
</template>

<style scoped>
.smk-est-card {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  padding: 10px 10px;
  border-radius: 8px;
  background: var(--smk-surface-2);
  border: 1px solid var(--smk-border);
}

.smk-est-col {
  min-width: 0;
  padding-right: 6px;
}

.smk-est-col-div {
  border-left: 1px solid var(--smk-border-strong);
  padding-left: 9px;
}

.smk-est-lbl {
  font-size: 11px;
  color: var(--smk-text-3);
}

.smk-est-val {
  font-size: 13.5px;
  font-weight: 600;
  color: var(--smk-text);
  letter-spacing: -0.015em;
  margin-top: 3px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.smk-levels-toggle {
  width: 100%;
  border: none;
  background: transparent;
  padding: 3px 0;
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: 12px;
  font-weight: 500;
  color: var(--smk-text-2);
  cursor: pointer;
}

.smk-levels-toggle:hover {
  color: var(--smk-text);
}

.smk-sampled-tag {
  font-size: 11px;
  color: var(--smk-accent-deep);
  font-weight: 500;
}

.smk-levels-list {
  display: flex;
  flex-direction: column;
  gap: 4px;
  max-height: 130px;
  overflow-y: auto;
  padding: 6px 2px 2px;
  border-top: 1px solid var(--smk-border);
  font-size: 11px;
  color: var(--smk-text-2);
}

.smk-level-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.smk-level-z {
  font-weight: 600;
  color: var(--smk-text);
}

.smk-level-stat {
  color: var(--smk-text-3);
}

.smk-est-empty {
  padding: 12px 10px;
  border-radius: 8px;
  background: var(--smk-surface-2);
  border: 1px solid var(--smk-border);
  font-size: 11.5px;
  color: var(--smk-text-3);
  text-align: center;
}
</style>
