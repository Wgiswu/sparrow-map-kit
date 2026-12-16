<script setup lang="ts">
import { computed } from 'vue'
import { NTooltip } from 'naive-ui'
import { useDatum } from '@/composables/useDatum'
import { useMapStore } from '@/stores/map'
import { useSettingsStore } from '@/stores/settings'
import { tileOf } from '@/utils/tile'

const mapStore = useMapStore()
const settingsStore = useSettingsStore()
const { cursorBoth } = useDatum()

const tileCoord = computed(() => {
  const z = Math.max(0, Math.min(22, Math.round(mapStore.currentZoom)))
  const [lng, lat] = mapStore.cursorLngLat
  return tileOf(lng, lat, z)
})

const PROXY_LABEL: Record<string, string> = {
  none: '直连',
  system: '系统代理',
  http: 'HTTP 代理',
  socks5: 'SOCKS5 代理',
}
</script>

<template>
  <NTooltip trigger="hover" placement="top-end">
    <template #trigger>
      <footer class="smk-hud-pill smk-telemetry-pill smk-mono">
        <span class="smk-tele-coords">
          <span class="smk-tele-k">WGS84</span>
          {{ cursorBoth.wgs[0].toFixed(4) }}, {{ cursorBoth.wgs[1].toFixed(4) }}
        </span>
        <span class="smk-tele-dot-sep">·</span>
        <span class="smk-tele-z">Z {{ mapStore.currentZoom.toFixed(1) }}</span>
      </footer>
    </template>
    <div class="smk-mono" style="font-size: 11px; line-height: 1.65">
      <div>WGS84: {{ cursorBoth.wgs[0].toFixed(5) }}, {{ cursorBoth.wgs[1].toFixed(5) }}</div>
      <div>GCJ02: {{ cursorBoth.gcj[0].toFixed(5) }}, {{ cursorBoth.gcj[1].toFixed(5) }}</div>
      <div>瓦片坐标: {{ tileCoord.z }}/{{ tileCoord.x }}/{{ tileCoord.y }}</div>
      <div>网络模式: {{ PROXY_LABEL[settingsStore.settings.net.proxy.mode] ?? '系统代理' }}</div>
    </div>
  </NTooltip>
</template>

<style scoped>
.smk-telemetry-pill {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  height: 32px;
  padding: 0 12px;
  font-size: 11px;
  color: var(--smk-text-2);
  white-space: nowrap;
  user-select: none;
  cursor: default;
}

.smk-tele-k {
  color: var(--smk-text-3);
  font-weight: 600;
  margin-right: 4px;
}

.smk-tele-z {
  color: var(--smk-text);
  font-weight: 600;
}

.smk-tele-dot-sep {
  color: var(--smk-border-strong);
}
</style>
