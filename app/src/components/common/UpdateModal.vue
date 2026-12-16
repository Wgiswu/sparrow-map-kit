<script setup lang="ts">
import { computed } from 'vue'
import { NAlert, NButton, NModal, NProgress, NTag } from 'naive-ui'
import { useUpdaterStore } from '@/stores/updater'
import { formatBytes } from '@/utils/format'
import appIconUrl from '@/assets/app-icon.png'
import SmkIcon from './SmkIcon.vue'

const updater = useUpdaterStore()

const isWorking = computed(
  () =>
    updater.status === 'downloading' ||
    updater.status === 'verifying' ||
    updater.status === 'installing',
)

const formattedPubDate = computed(() => {
  const raw = updater.info?.pubDate
  if (!raw) return ''
  const dt = new Date(raw)
  if (Number.isNaN(dt.getTime())) return raw.slice(0, 10)
  return `${dt.getFullYear()}-${String(dt.getMonth() + 1).padStart(2, '0')}-${String(dt.getDate()).padStart(2, '0')}`
})

const stageLabel = computed(() => {
  switch (updater.status) {
    case 'downloading':
      if (updater.totalBytes && updater.totalBytes > 0) {
        return `正在下载安装包… ${formatBytes(updater.downloadedBytes)} / ${formatBytes(updater.totalBytes)}`
      }
      return `正在下载安装包… ${formatBytes(updater.downloadedBytes)}`
    case 'verifying':
      return '下载完成，正在校验 Ed25519 数字签名…'
    case 'installing':
      return '签名校验通过，正在启动安装程序并自动重启…'
    default:
      return ''
  }
})
</script>

<template>
  <NModal
    :show="updater.modalOpen"
    preset="card"
    :closable="!isWorking"
    :mask-closable="!isWorking"
    style="width: 480px; max-width: calc(100vw - 32px)"
    @update:show="(v: boolean) => (!v ? updater.closeModal() : updater.openModal())"
  >
    <template #header>
      <div style="display: flex; align-items: center; gap: 10px">
        <img
          :src="appIconUrl"
          alt="麻雀地图工具箱"
          style="width: 26px; height: 26px; border-radius: 7px; display: block"
        />
        <span>{{ updater.hasUpdate ? '发现新版本' : '在线更新' }}</span>
      </div>
    </template>

    <div style="display: flex; flex-direction: column; gap: 14px">
      <!-- 版本对比卡 -->
      <div v-if="updater.hasUpdate && updater.info" class="smk-upd-hero">
        <div style="display: flex; align-items: center; justify-content: space-between; gap: 8px">
          <div style="display: flex; align-items: center; gap: 8px">
            <NTag size="small" :bordered="false" class="smk-mono">
              v{{ updater.info.currentVersion }}
            </NTag>
            <span style="color: var(--smk-text-3); font-size: 12px">→</span>
            <NTag size="small" type="primary" :bordered="false" class="smk-mono">
              v{{ updater.info.version }}
            </NTag>
          </div>
          <span v-if="formattedPubDate" class="smk-mono" style="font-size: 11.5px; color: var(--smk-text-3)">
            {{ formattedPubDate }}
          </span>
        </div>

        <div class="smk-upd-notes">
          {{ updater.info.notes?.trim() || '包含问题修复与体验优化，建议立即更新。' }}
        </div>
      </div>

      <!-- 下载与安装进度 -->
      <div v-if="isWorking" class="smk-upd-progress">
        <div style="display: flex; align-items: center; justify-content: space-between; gap: 8px">
          <span style="font-size: 12px; color: var(--smk-text-2)">{{ stageLabel }}</span>
          <span class="smk-mono" style="font-size: 12px; font-weight: 600; color: var(--smk-accent)">
            {{ updater.progressPercent }}%
          </span>
        </div>
        <NProgress
          type="line"
          :percentage="updater.progressPercent"
          :processing="updater.status === 'downloading' || updater.status === 'verifying'"
          :show-indicator="false"
          :height="7"
          border-radius="999px"
        />
      </div>

      <!-- 错误提示 -->
      <NAlert v-if="updater.errorMessage" type="error" :bordered="false" size="small">
        {{ updater.errorMessage }}
      </NAlert>

      <!-- 安全与数据保留提示 -->
      <div class="smk-upd-footnote">
        <SmkIcon name="lock" :size="13" style="flex-shrink: 0; margin-top: 1px" />
        <span>
          更新包已启用 Ed25519 数字签名校验；安装时将静默覆盖程序文件并自动重启，完整保留所有已下载瓦片、工作区与凭据配置。
        </span>
      </div>
    </div>

    <template #footer>
      <div style="display: flex; align-items: center; justify-content: space-between; gap: 8px">
        <NButton text size="small" type="default" @click="updater.openReleasesPage">
          <template #icon><SmkIcon name="external-link" :size="13" /></template>
          打开发布页
        </NButton>

        <div style="display: flex; align-items: center; gap: 8px">
          <NButton v-if="!isWorking" size="small" @click="updater.dismissCurrentVersion">
            {{ updater.hasUpdate ? '稍后提醒' : '关闭' }}
          </NButton>
          <NButton
            v-if="updater.hasUpdate"
            size="small"
            type="primary"
            :loading="isWorking"
            @click="updater.startUpdate"
          >
            <template #icon><SmkIcon name="download" :size="14" /></template>
            {{ isWorking ? '更新中…' : '立即更新并重启' }}
          </NButton>
          <NButton
            v-else
            size="small"
            type="primary"
            :loading="updater.status === 'checking'"
            @click="updater.check({ silent: false })"
          >
            <template #icon><SmkIcon name="refresh" :size="14" /></template>
            重新检查
          </NButton>
        </div>
      </div>
    </template>
  </NModal>
</template>

<style scoped>
.smk-upd-hero {
  padding: 12px;
  border-radius: 10px;
  background: var(--smk-surface-2);
  border: 1px solid var(--smk-border);
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.smk-upd-notes {
  font-size: 12.5px;
  line-height: 1.65;
  color: var(--smk-text);
  white-space: pre-wrap;
  max-height: 220px;
  overflow-y: auto;
  padding-right: 4px;
}

.smk-upd-progress {
  display: flex;
  flex-direction: column;
  gap: 7px;
  padding: 10px 12px;
  border-radius: 9px;
  background: var(--smk-accent-soft);
  border: 1px solid var(--smk-accent-border);
}

.smk-upd-footnote {
  display: flex;
  align-items: flex-start;
  gap: 6px;
  font-size: 11.5px;
  color: var(--smk-text-3);
  line-height: 1.5;
}
</style>
