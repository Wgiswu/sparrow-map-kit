<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import {
  NConfigProvider,
  NDialogProvider,
  NMessageProvider,
  NNotificationProvider,
  dateZhCN,
  zhCN as naiveZhCN,
} from 'naive-ui'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { useSettingsStore } from '@/stores/settings'
import { useSourcesStore } from '@/stores/sources'
import { useTaskStore } from '@/stores/tasks'
import { useUpdaterStore } from '@/stores/updater'
import { useTaskEvents } from '@/composables/useTaskEvents'
import { isTauriRuntime } from '@/api/invoke'
import { logFrontend } from '@/api/system'
import { darkThemeOverrides, lightThemeOverrides } from '@/styles/theme'
import SmkIcon from '@/components/common/SmkIcon.vue'
import StartupSplash from '@/components/common/StartupSplash.vue'
import TitleBar from '@/components/common/TitleBar.vue'
import UpdateModal from '@/components/common/UpdateModal.vue'

const settingsStore = useSettingsStore()
const sourcesStore = useSourcesStore()
const taskStore = useTaskStore()
const updaterStore = useUpdaterStore()

useTaskEvents()

const inTauri = isTauriRuntime()
const previewBannerVisible = ref(!inTauri)
const splashVisible = ref(true)
const bootReady = ref(false)
const bootStatus = ref('正在加载本地配置…')

const themeOverrides = computed(() =>
  settingsStore.isDark ? darkThemeOverrides : lightThemeOverrides,
)

watch(
  () => settingsStore.isDark,
  (dark) => {
    document.documentElement.dataset.theme = dark ? 'dark' : 'light'
  },
  { immediate: true },
)

onMounted(async () => {
  if (!inTauri) {
    bootStatus.value = '地图引擎就绪'
    bootReady.value = true
    return
  }

  await Promise.allSettled([settingsStore.load()])
  try {
    await getCurrentWindow().show()
  } catch {
    // 非 Tauri 环境忽略
  }

  bootStatus.value = '正在初始化图源与任务引擎…'
  await Promise.allSettled([sourcesStore.refresh(), taskStore.refresh()])
  bootStatus.value = '引擎就绪，正在进入工作台'
  bootReady.value = true

  if (settingsStore.settings.ui.autoCheckUpdate) {
    setTimeout(() => {
      void updaterStore.check({ silent: true })
    }, 3500)
  }

  try {
    await logFrontend('info', 'startup: ui_ready')
  } catch {
    // 忽略日志上报错误
  }
})
</script>

<template>
  <NConfigProvider
    :theme="settingsStore.naiveTheme"
    :theme-overrides="themeOverrides"
    :locale="naiveZhCN"
    :date-locale="dateZhCN"
    style="height: 100vh"
  >
    <NMessageProvider>
      <NNotificationProvider>
        <NDialogProvider>
          <div class="smk-app-frame">
            <!-- 48px 一体化桌面顶栏（品牌 + 居中主导航 + 设置/窗口控制） -->
            <TitleBar />

            <!-- 100% 全宽工作舞台 -->
            <main class="smk-main-stage">
              <div
                v-if="previewBannerVisible"
                style="
                  height: 30px;
                  padding: 0 16px;
                  background: var(--smk-info-soft);
                  color: var(--smk-info);
                  border-bottom: 1px solid var(--smk-border);
                  font-size: 12px;
                  display: flex;
                  align-items: center;
                  justify-content: space-between;
                  gap: 10px;
                  flex-shrink: 0;
                "
              >
                <span style="display: inline-flex; align-items: center; gap: 6px; min-width: 0">
                  <SmkIcon name="info" :size="13" />
                  <span style="overflow: hidden; text-overflow: ellipsis; white-space: nowrap">
                    浏览器预览模式（完整下载与离线协议请在桌面端使用）
                  </span>
                </span>
                <button
                  type="button"
                  style="
                    border: none;
                    background: transparent;
                    color: inherit;
                    cursor: pointer;
                    display: inline-flex;
                    padding: 2px;
                  "
                  aria-label="关闭提示"
                  @click="previewBannerVisible = false"
                >
                  <SmkIcon name="x" :size="13" />
                </button>
              </div>

              <div style="flex: 1; min-height: 0; overflow: auto">
                <RouterView v-slot="{ Component }">
                  <KeepAlive include="MapWorkspace">
                    <component :is="Component" />
                  </KeepAlive>
                </RouterView>
              </div>
            </main>
          </div>

          <StartupSplash
            v-if="splashVisible"
            :ready="bootReady"
            :status-text="bootStatus"
            @done="splashVisible = false"
          />
          <UpdateModal />
        </NDialogProvider>
      </NNotificationProvider>
    </NMessageProvider>
  </NConfigProvider>
</template>
