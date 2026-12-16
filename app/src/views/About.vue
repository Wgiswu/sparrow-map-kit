<script setup lang="ts">
import { onMounted, ref } from 'vue'
import {
  NButton,
  NCard,
  NCollapse,
  NCollapseItem,
  NSpace,
  NTag,
  NText,
} from 'naive-ui'
import { isTauriRuntime } from '@/api/invoke'
import { getAppInfo, getSystemStats, openPath } from '@/api/system'
import { notifyError } from '@/api/error'
import type { AppInfo, SystemStats } from '@/api/types'
import { formatBytes } from '@/utils/format'
import { smkUrl } from '@/utils/smkUrl'
import { zhCN } from '@/locales/zh-CN'
import { useUpdaterStore } from '@/stores/updater'
import appIconUrl from '@/assets/app-icon.png'
import SmkIcon from '@/components/common/SmkIcon.vue'

const isDev = import.meta.env.DEV
const updater = useUpdaterStore()
const info = ref<AppInfo | null>(null)
const stats = ref<SystemStats | null>(null)
const spikeRunning = ref(false)
const spikeResult = ref<string>('')

async function loadInfo(): Promise<void> {
  if (!isTauriRuntime()) return
  try {
    info.value = await getAppInfo()
    stats.value = await getSystemStats()
  } catch (e) {
    notifyError(e)
  }
}

async function testErrorNotification(): Promise<void> {
  try {
    await openPath('Z:\\__sparrow_not_exists__')
  } catch (e) {
    notifyError(e)
  }
}

async function runRangeSpike(): Promise<void> {
  spikeRunning.value = true
  spikeResult.value = '正在测试自定义协议 Range 与 100 MB 吞吐…'
  try {
    const t0 = performance.now()
    const fullResp = await fetch(smkUrl('/spike/range/104857600'))
    const fullBuf = await fullResp.arrayBuffer()
    const elapsedSec = (performance.now() - t0) / 1000
    const mbps = fullBuf.byteLength / (1024 * 1024) / Math.max(0.001, elapsedSec)

    const partResp = await fetch(smkUrl('/spike/range/104857600'), {
      headers: { Range: 'bytes=1000-1999' },
    })
    const partBuf = new Uint8Array(await partResp.arrayBuffer())
    let valid = partResp.status === 206 && partBuf.length === 1000
    if (valid) {
      for (let i = 0; i < 1000; i += 1) {
        if (partBuf[i] !== (1000 + i) % 251) {
          valid = false
          break
        }
      }
    }

    spikeResult.value = `全量 ${formatBytes(fullBuf.byteLength)} 用时 ${elapsedSec.toFixed(2)}s（${mbps.toFixed(1)} MB/s）；Range 206 校验: ${valid ? '通过' : '失败'} (status=${partResp.status}, len=${partBuf.length})`
  } catch (e) {
    spikeResult.value = `测试失败: ${String(e)}`
  } finally {
    spikeRunning.value = false
  }
}

onMounted(() => {
  void loadInfo()
})
</script>

<template>
  <div class="smk-page">
    <div class="smk-page-centered">
      <!-- 顶部 Hero -->
      <div
        class="smk-surface-card"
        style="
          display: flex;
          align-items: center;
          justify-content: space-between;
          gap: 16px;
          margin-bottom: 16px;
          flex-wrap: wrap;
        "
      >
        <div style="display: flex; align-items: center; gap: 14px">
          <img
            :src="appIconUrl"
            alt="麻雀地图工具箱"
            style="width: 46px; height: 46px; display: block; flex-shrink: 0; border-radius: 11px"
          />
          <div>
            <div style="display: flex; align-items: center; gap: 8px">
              <h1 class="smk-page-title" style="font-size: 19px">{{ zhCN.appName }}</h1>
              <NTag v-if="info" size="small" type="primary" :bordered="false" class="smk-num">
                v{{ info.version }}
              </NTag>
            </div>
            <div class="smk-page-sub">
              {{ zhCN.appSubTitle }} · Rust + Tauri v2 + Vue 3 + MapLibre + CesiumJS 离线地图下载、服务发布与 3D 地形工具箱
            </div>
          </div>
        </div>
        <NSpace :size="8">
          <NButton
            v-if="updater.hasUpdate && updater.info?.version"
            size="small"
            type="primary"
            @click="updater.openModal()"
          >
            <template #icon><SmkIcon name="download" :size="14" /></template>
            更新至 v{{ updater.info.version }}
          </NButton>
          <NButton
            v-else
            size="small"
            type="primary"
            secondary
            :loading="updater.status === 'checking'"
            @click="updater.check({ silent: false })"
          >
            <template #icon><SmkIcon name="download" :size="14" /></template>
            检查更新
          </NButton>
          <NButton size="small" secondary @click="loadInfo">
            <template #icon><SmkIcon name="refresh" :size="14" /></template>
            刷新状态
          </NButton>
        </NSpace>
      </div>

      <!-- 遥测数据卡片 -->
      <div v-if="info" class="smk-stat-grid">
        <div class="smk-stat-card">
          <span class="smk-stat-label">构建日期</span>
          <span class="smk-stat-value smk-mono" style="font-size: 14px">{{ info.buildDate }}</span>
        </div>
        <div class="smk-stat-card">
          <span class="smk-stat-label">Tauri / WebView</span>
          <span class="smk-stat-value smk-mono" style="font-size: 12.5px">
            {{ info.tauriVersion }} / {{ info.webviewVersion }}
          </span>
        </div>
        <div v-if="stats" class="smk-stat-card">
          <span class="smk-stat-label">后端内存 (RSS)</span>
          <span class="smk-stat-value smk-mono" style="font-size: 15px; color: var(--smk-accent)">
            {{ formatBytes(stats.memRssBytes) }}
          </span>
        </div>
        <div v-if="stats" class="smk-stat-card">
          <span class="smk-stat-label">CPU 占用</span>
          <span class="smk-stat-value smk-mono" style="font-size: 15px">
            {{ stats.cpuPercent.toFixed(1) }} %
          </span>
        </div>
      </div>

      <NSpace vertical :size="16">
        <NCard v-if="info" title="存储目录" size="small">
          <div style="display: flex; flex-direction: column; gap: 10px">
            <div
              style="
                display: flex;
                align-items: center;
                justify-content: space-between;
                gap: 12px;
                padding: 8px 10px;
                background: var(--smk-surface-2);
                border-radius: 8px;
              "
            >
              <div>
                <div style="font-size: 12px; color: var(--smk-text-3)">工作区目录</div>
                <NText code>{{ info.workspaceDir }}</NText>
              </div>
              <NButton size="tiny" secondary @click="openPath(info.workspaceDir)">
                <template #icon><SmkIcon name="folder" :size="13" /></template>
                打开目录
              </NButton>
            </div>
            <div
              style="
                display: flex;
                align-items: center;
                justify-content: space-between;
                gap: 12px;
                padding: 8px 10px;
                background: var(--smk-surface-2);
                border-radius: 8px;
              "
            >
              <div>
                <div style="font-size: 12px; color: var(--smk-text-3)">日志目录</div>
                <NText code>{{ info.logDir }}</NText>
              </div>
              <NButton size="tiny" secondary @click="openPath(info.logDir)">
                <template #icon><SmkIcon name="folder" :size="13" /></template>
                打开日志
              </NButton>
            </div>
          </div>
        </NCard>

        <NCard title="开源协议与声明" size="small">
          <NText depth="3">{{ zhCN.disclaimer }} 开源许可协议：MIT OR Apache-2.0。</NText>
        </NCard>

        <NCard v-if="isDev" size="small">
          <NCollapse>
            <NCollapseItem title="开发者工具（M0 Spike 验证）" name="devtools">
              <NSpace vertical :size="12">
                <NSpace>
                  <NButton :loading="spikeRunning" type="primary" size="small" @click="runRangeSpike">
                    运行 smk:// Range & 100MB 吞吐测试
                  </NButton>
                  <NButton size="small" secondary @click="testErrorNotification">
                    测试错误通知弹窗
                  </NButton>
                </NSpace>
                <NText v-if="spikeResult" code>{{ spikeResult }}</NText>
              </NSpace>
            </NCollapseItem>
          </NCollapse>
        </NCard>
      </NSpace>
    </div>
  </div>
</template>
