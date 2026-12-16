import { computed, ref } from 'vue'
import { defineStore } from 'pinia'
import { openUrl } from '@tauri-apps/plugin-opener'
import { isTauriRuntime } from '@/api/invoke'
import { checkForUpdate, downloadAndInstallUpdate } from '@/api/system'
import { notifyError, notifyInfo, notifySuccess, toAppError } from '@/api/error'
import type { UpdateCheckResult, UpdateProgressPayload } from '@/api/types'

export type UpdateStatus =
  | 'idle'
  | 'checking'
  | 'upToDate'
  | 'available'
  | 'downloading'
  | 'verifying'
  | 'installing'
  | 'error'

export const GITHUB_RELEASES_URL = 'https://github.com/Wgiswu/sparrow-map-kit/releases/latest'
const DISMISSED_VERSION_KEY = 'smk.updater.dismissedVersion.v1'

function loadDismissedVersion(): string | null {
  try {
    return localStorage.getItem(DISMISSED_VERSION_KEY)
  } catch {
    return null
  }
}

export const useUpdaterStore = defineStore('updater', () => {
  const status = ref<UpdateStatus>('idle')
  const info = ref<UpdateCheckResult | null>(null)
  const downloadedBytes = ref(0)
  const totalBytes = ref<number | null>(null)
  const errorMessage = ref<string | null>(null)
  const modalOpen = ref(false)
  const dismissedVersion = ref<string | null>(loadDismissedVersion())

  const hasUpdate = computed(() => Boolean(info.value?.available && info.value.version))
  const isBusy = computed(
    () =>
      status.value === 'checking' ||
      status.value === 'downloading' ||
      status.value === 'verifying' ||
      status.value === 'installing',
  )
  const progressPercent = computed(() => {
    if (status.value === 'verifying' || status.value === 'installing') return 100
    const total = totalBytes.value
    if (!total || total <= 0) return 0
    return Math.min(100, Math.round((downloadedBytes.value / total) * 100))
  })

  function openModal(): void {
    modalOpen.value = true
  }

  function closeModal(): void {
    if (
      status.value === 'downloading' ||
      status.value === 'verifying' ||
      status.value === 'installing'
    ) {
      return
    }
    modalOpen.value = false
  }

  function dismissCurrentVersion(): void {
    const v = info.value?.version
    if (v) {
      dismissedVersion.value = v
      try {
        localStorage.setItem(DISMISSED_VERSION_KEY, v)
      } catch {
        // ignore
      }
    }
    modalOpen.value = false
  }

  function applyProgress(payload: UpdateProgressPayload): void {
    downloadedBytes.value = payload.downloadedBytes
    totalBytes.value = payload.totalBytes
    if (payload.stage === 'verifying') {
      status.value = 'verifying'
    } else if (payload.stage === 'installing') {
      status.value = 'installing'
    } else {
      status.value = 'downloading'
    }
  }

  async function check(options?: { silent?: boolean }): Promise<UpdateCheckResult | null> {
    const silent = options?.silent ?? false
    if (!isTauriRuntime()) {
      if (!silent) {
        notifyInfo('在线更新检查需要在桌面端应用中使用')
      }
      return null
    }
    if (
      status.value === 'checking' ||
      status.value === 'downloading' ||
      status.value === 'verifying' ||
      status.value === 'installing'
    ) {
      return info.value
    }

    status.value = 'checking'
    errorMessage.value = null
    try {
      const res = await checkForUpdate()
      info.value = res
      if (res.available && res.version) {
        status.value = 'available'
        if (!silent || dismissedVersion.value !== res.version) {
          modalOpen.value = true
        }
      } else {
        status.value = 'upToDate'
        if (!silent) {
          notifySuccess(`当前已是最新版本 v${res.currentVersion}`)
        }
      }
      return res
    } catch (e) {
      const appErr = toAppError(e)
      errorMessage.value = appErr.message
      status.value = 'error'
      if (!silent) {
        notifyError(e)
        modalOpen.value = true
      }
      return null
    }
  }

  async function startUpdate(): Promise<void> {
    if (!isTauriRuntime()) return
    if (
      status.value === 'downloading' ||
      status.value === 'verifying' ||
      status.value === 'installing'
    ) {
      return
    }
    errorMessage.value = null
    downloadedBytes.value = 0
    totalBytes.value = null
    status.value = 'downloading'
    try {
      await downloadAndInstallUpdate()
    } catch (e) {
      errorMessage.value = toAppError(e).message
      status.value = 'error'
      notifyError(e)
    }
  }

  async function openReleasesPage(): Promise<void> {
    try {
      if (isTauriRuntime()) {
        await openUrl(GITHUB_RELEASES_URL)
      } else {
        window.open(GITHUB_RELEASES_URL, '_blank', 'noopener,noreferrer')
      }
    } catch (e) {
      notifyError(e)
    }
  }

  return {
    status,
    info,
    downloadedBytes,
    totalBytes,
    errorMessage,
    modalOpen,
    dismissedVersion,
    hasUpdate,
    isBusy,
    progressPercent,
    openModal,
    closeModal,
    dismissCurrentVersion,
    applyProgress,
    check,
    startUpdate,
    openReleasesPage,
  }
})
