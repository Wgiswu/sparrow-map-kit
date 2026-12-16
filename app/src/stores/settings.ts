import { computed, ref } from 'vue'
import { defineStore } from 'pinia'
import { usePreferredDark } from '@vueuse/core'
import { darkTheme } from 'naive-ui'
import { getSettings, setSettings } from '@/api/settings'
import { notifyError } from '@/api/error'
import type { Settings } from '@/api/types'

const DEFAULT_SETTINGS: Settings = {
  net: {
    proxy: { mode: 'system', url: '' },
    userAgent: '',
    connectTimeoutMs: 5000,
    requestTimeoutMs: 20000,
  },
  download: {
    globalConcurrency: 64,
    perHostConcurrency: 16,
    retries: 3,
    failureRounds: 3,
    maxRunningTasks: 3,
  },
  export: { memoryBudgetMb: 512 },
  preview: { cacheMb: 64 },
  server: { port: 0, autoStart: false, lan: false },
  ui: {
    theme: 'light',
    closeToTray: true,
    floatingWindow: false,
    trayHintShown: false,
    autoCheckUpdate: true,
  },
  log: { level: 'info' },
}

export const useSettingsStore = defineStore('settings', () => {
  const settings = ref<Settings>(DEFAULT_SETTINGS)
  const loaded = ref(false)
  const preferredDark = usePreferredDark()

  const isDark = computed(() => {
    const mode = settings.value.ui.theme
    if (mode === 'dark') return true
    if (mode === 'light') return false
    return preferredDark.value
  })

  const naiveTheme = computed(() => (isDark.value ? darkTheme : null))

  async function load(): Promise<void> {
    try {
      settings.value = await getSettings()
      loaded.value = true

      // 升级至全新浅色暖白陶瓷工作台时做一次平滑迁移，后续完全尊重用户手动切换
      const migratedKey = 'smk.porcelainLightMigrated.v2'
      try {
        if (!localStorage.getItem(migratedKey)) {
          localStorage.setItem(migratedKey, '1')
          if (settings.value.ui.theme !== 'light') {
            settings.value = await setSettings({ ui: { theme: 'light' } })
          }
        }
      } catch {
        // ignore storage errors
      }
    } catch (e) {
      notifyError(e)
    }
  }

  async function patch(partial: Record<string, unknown>): Promise<boolean> {
    try {
      settings.value = await setSettings(partial)
      return true
    } catch (e) {
      notifyError(e)
      return false
    }
  }

  return { settings, loaded, isDark, naiveTheme, load, patch }
})
