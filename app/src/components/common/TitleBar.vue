<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { NTooltip } from 'naive-ui'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { isTauriRuntime } from '@/api/invoke'
import { useTaskStore } from '@/stores/tasks'
import { useUpdaterStore } from '@/stores/updater'
import appIconUrl from '@/assets/app-icon.png'
import SmkIcon from '@/components/common/SmkIcon.vue'

interface NavTab {
  path: string
  label: string
  badge?: number
}

const route = useRoute()
const router = useRouter()
const taskStore = useTaskStore()
const updaterStore = useUpdaterStore()

const inTauri = isTauriRuntime()
const isMaximized = ref(false)
let unlistenResize: (() => void) | null = null

const primaryTabs = computed<NavTab[]>(() => [
  { path: '/map', label: '工作台' },
  { path: '/tasks', label: '任务中心', badge: taskStore.runningCount },
  { path: '/datasets', label: '离线数据集' },
  { path: '/sources', label: '图源管理' },
])

function go(path: string): void {
  if (route.path !== path) {
    void router.push(path)
  }
}

async function syncMaximized(): Promise<void> {
  if (!inTauri) return
  try {
    isMaximized.value = await getCurrentWindow().isMaximized()
  } catch {
    // ignore
  }
}

async function minimizeWindow(): Promise<void> {
  if (!inTauri) return
  try {
    await getCurrentWindow().minimize()
  } catch {
    // ignore
  }
}

async function toggleMaximizeWindow(): Promise<void> {
  if (!inTauri) return
  try {
    await getCurrentWindow().toggleMaximize()
    await syncMaximized()
  } catch {
    // ignore
  }
}

async function closeWindow(): Promise<void> {
  if (!inTauri) return
  try {
    await getCurrentWindow().close()
  } catch {
    // ignore
  }
}

onMounted(async () => {
  if (!inTauri) return
  await syncMaximized()
  try {
    unlistenResize = await getCurrentWindow().onResized(() => {
      void syncMaximized()
    })
  } catch {
    // ignore
  }
})

onBeforeUnmount(() => {
  unlistenResize?.()
  unlistenResize = null
})
</script>

<template>
  <header class="smk-topbar" data-tauri-drag-region @dblclick.self="toggleMaximizeWindow">
    <!-- 左侧：轻质钴蓝罗盘徽标 + 麻雀地图 + 克制学习研究版标识 -->
    <div class="smk-topbar-left" data-tauri-drag-region @dblclick="toggleMaximizeWindow">
      <button
        type="button"
        class="smk-brand-btn"
        title="麻雀地图工具箱"
        @click="go('/map')"
      >
        <img :src="appIconUrl" alt="麻雀地图工具箱" class="smk-brand-icon" />
        <span class="smk-brand-name">麻雀地图工具箱</span>
      </button>

      <NTooltip trigger="hover" placement="bottom">
        <template #trigger>
          <span class="smk-edition-pill" data-tauri-drag-region>学习研究版</span>
        </template>
        仅供个人学习与科研使用，禁止用于商业用途
      </NTooltip>
    </div>

    <!-- 中央：极简下划线文本导航（完全无厚重边框） -->
    <nav class="smk-topbar-nav" aria-label="主导航">
      <button
        v-for="tab in primaryTabs"
        :key="tab.path"
        type="button"
        class="smk-nav-tab"
        :class="{ 'is-active': route.path === tab.path }"
        @click="go(tab.path)"
      >
        <span>{{ tab.label }}</span>
        <span v-if="tab.badge && tab.badge > 0" class="smk-nav-badge smk-mono">
          {{ tab.badge }}
        </span>
      </button>
    </nav>

    <!-- 右侧：更新提示 / 设置 / 关于 + 细线 + 原生窗口控制 -->
    <div class="smk-topbar-right" data-tauri-drag-region @dblclick.self="toggleMaximizeWindow">
      <NTooltip v-if="updaterStore.hasUpdate && updaterStore.info?.version" trigger="hover" placement="bottom">
        <template #trigger>
          <button
            type="button"
            class="smk-update-pill"
            aria-label="发现新版本，点击查看更新"
            @click="updaterStore.openModal()"
          >
            <span class="smk-update-dot" />
            <span class="smk-mono">v{{ updaterStore.info.version }}</span>
          </button>
        </template>
        发现新版本 v{{ updaterStore.info.version }}，点击一键在线更新
      </NTooltip>

      <NTooltip trigger="hover" placement="bottom">
        <template #trigger>
          <button
            type="button"
            class="smk-top-icon-btn"
            :class="{ 'is-active': route.path === '/settings' }"
            aria-label="系统设置"
            @click="go('/settings')"
          >
            <SmkIcon name="settings" :size="15" />
          </button>
        </template>
        系统设置
      </NTooltip>

      <NTooltip trigger="hover" placement="bottom">
        <template #trigger>
          <button
            type="button"
            class="smk-top-icon-btn"
            :class="{ 'is-active': route.path === '/about' }"
            aria-label="关于"
            @click="go('/about')"
          >
            <SmkIcon name="info" :size="15" />
          </button>
        </template>
        关于与诊断
      </NTooltip>

      <template v-if="inTauri">
        <span class="smk-topbar-divider" />

        <button
          type="button"
          class="smk-win-btn"
          aria-label="最小化"
          title="最小化"
          @click="minimizeWindow"
        >
          <svg width="11" height="11" viewBox="0 0 11 11" fill="none" stroke="currentColor" stroke-width="1.2">
            <line x1="1.5" y1="5.5" x2="9.5" y2="5.5" />
          </svg>
        </button>

        <button
          type="button"
          class="smk-win-btn"
          :aria-label="isMaximized ? '向下还原' : '最大化'"
          :title="isMaximized ? '向下还原' : '最大化'"
          @click="toggleMaximizeWindow"
        >
          <svg
            v-if="!isMaximized"
            width="11"
            height="11"
            viewBox="0 0 11 11"
            fill="none"
            stroke="currentColor"
            stroke-width="1.15"
          >
            <rect x="1.75" y="1.75" width="7.5" height="7.5" rx="1" />
          </svg>
          <svg
            v-else
            width="11"
            height="11"
            viewBox="0 0 11 11"
            fill="none"
            stroke="currentColor"
            stroke-width="1.15"
          >
            <rect x="1.5" y="3" width="6.5" height="6.5" rx="1" />
            <path d="M3.2 3V2a1 1 0 0 1 1-1h4.8a1 1 0 0 1 1 1v4.8a1 1 0 0 1-1 1H8" />
          </svg>
        </button>

        <button
          type="button"
          class="smk-win-btn is-close"
          aria-label="关闭窗口"
          title="关闭"
          @click="closeWindow"
        >
          <svg width="11" height="11" viewBox="0 0 11 11" fill="none" stroke="currentColor" stroke-width="1.2">
            <line x1="2" y1="2" x2="9" y2="9" />
            <line x1="9" y1="2" x2="2" y2="9" />
          </svg>
        </button>
      </template>
    </div>
  </header>
</template>

<style scoped>
.smk-topbar {
  height: 44px;
  flex-shrink: 0;
  display: grid;
  grid-template-columns: 1fr auto 1fr;
  align-items: center;
  background: var(--smk-chrome);
  border-bottom: 1px solid var(--smk-border);
  user-select: none;
  z-index: 50;
  position: relative;
}

.smk-topbar-left {
  display: flex;
  align-items: center;
  gap: 8px;
  padding-left: 14px;
  height: 100%;
  min-width: 0;
}

.smk-brand-btn {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  border: none;
  background: transparent;
  padding: 2px 4px 2px 0;
  border-radius: 7px;
  cursor: pointer;
  color: var(--smk-text);
  transition: opacity 0.14s ease;
}

.smk-brand-btn:hover {
  opacity: 0.82;
}

.smk-brand-icon {
  width: 24px;
  height: 24px;
  display: block;
  flex-shrink: 0;
  border-radius: 6px;
}

.smk-brand-name {
  font-size: 13.5px;
  font-weight: 600;
  letter-spacing: -0.015em;
  white-space: nowrap;
}

.smk-edition-pill {
  padding: 1.5px 7px;
  border-radius: 5px;
  background: var(--smk-surface-2);
  border: 1px solid var(--smk-border);
  font-size: 10.5px;
  font-weight: 500;
  color: var(--smk-text-3);
  white-space: nowrap;
  cursor: default;
}

/* 中央极简底线导航 */
.smk-topbar-nav {
  display: inline-flex;
  align-items: stretch;
  height: 44px;
  gap: 4px;
}

.smk-nav-tab {
  position: relative;
  border: none;
  background: transparent;
  color: var(--smk-text-2);
  font-size: 12.5px;
  font-weight: 500;
  padding: 0 14px;
  display: inline-flex;
  align-items: center;
  gap: 6px;
  cursor: pointer;
  white-space: nowrap;
  transition: color 0.14s ease, background-color 0.14s ease;
}

.smk-nav-tab:hover {
  color: var(--smk-text);
  background: var(--smk-surface-2);
}

.smk-nav-tab.is-active {
  color: var(--smk-accent-deep);
  font-weight: 600;
}

.smk-nav-tab.is-active::after {
  content: '';
  position: absolute;
  left: 10px;
  right: 10px;
  bottom: 0;
  height: 2px;
  border-radius: 2px 2px 0 0;
  background: var(--smk-accent);
}

.smk-nav-badge {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 17px;
  height: 17px;
  padding: 0 5px;
  border-radius: 999px;
  background: var(--smk-accent-pill);
  color: var(--smk-accent-pill-text);
  font-size: 10.5px;
  font-weight: 600;
  line-height: 1;
}

.smk-nav-tab.is-active .smk-nav-badge {
  background: var(--smk-accent);
  color: #ffffff;
}

.smk-topbar-right {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  height: 100%;
  gap: 2px;
}

.smk-update-pill {
  height: 24px;
  padding: 0 9px;
  margin-right: 4px;
  border-radius: 999px;
  border: 1px solid var(--smk-accent-border);
  background: var(--smk-accent-soft);
  color: var(--smk-accent-deep);
  font-size: 11px;
  font-weight: 600;
  display: inline-flex;
  align-items: center;
  gap: 5px;
  cursor: pointer;
  white-space: nowrap;
  transition: background-color 0.14s ease, transform 0.14s ease;
}

.smk-update-pill:hover {
  background: var(--smk-accent-pill);
  transform: translateY(-0.5px);
}

.smk-update-dot {
  width: 6px;
  height: 6px;
  border-radius: 999px;
  background: #10b981;
  box-shadow: 0 0 0 2px rgba(16, 185, 129, 0.22);
}

.smk-top-icon-btn {
  width: 30px;
  height: 30px;
  border: none;
  border-radius: 7px;
  background: transparent;
  color: var(--smk-text-2);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  transition: background-color 0.14s ease, color 0.14s ease;
}

.smk-top-icon-btn:hover {
  background: var(--smk-surface-2);
  color: var(--smk-text);
}

.smk-top-icon-btn.is-active {
  background: var(--smk-accent-soft);
  color: var(--smk-accent);
}

.smk-topbar-divider {
  width: 1px;
  height: 16px;
  background: var(--smk-border-strong);
  margin: 0 6px;
  flex-shrink: 0;
}

.smk-win-btn {
  width: 42px;
  height: 44px;
  border: none;
  background: transparent;
  color: var(--smk-text-2);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  transition: background-color 0.12s ease, color 0.12s ease;
}

.smk-win-btn:hover {
  background: var(--smk-surface-2);
  color: var(--smk-text);
}

.smk-win-btn.is-close:hover {
  background: #dc2626;
  color: #ffffff;
}
</style>
