import { onUnmounted } from 'vue'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { isTauriRuntime } from '@/api/invoke'
import { useTaskStore } from '@/stores/tasks'
import { useUpdaterStore } from '@/stores/updater'
import { notifyInfo } from '@/api/error'
import type {
  TaskLog,
  TaskProgress,
  TaskStateChanged,
  UpdateProgressPayload,
} from '@/api/types'

export function useTaskEvents(): void {
  const taskStore = useTaskStore()
  const updaterStore = useUpdaterStore()
  const unlisteners: UnlistenFn[] = []

  if (!isTauriRuntime()) {
    return
  }

  void (async () => {
    unlisteners.push(
      await listen<TaskProgress>('task-progress-event', (ev) => {
        taskStore.applyProgress(ev.payload)
      }),
    )
    unlisteners.push(
      await listen<TaskStateChanged>('task-state-event', (ev) => {
        taskStore.applyState(ev.payload)
      }),
    )
    unlisteners.push(
      await listen<TaskLog>('task-log-event', (ev) => {
        taskStore.applyLog(ev.payload)
      }),
    )
    unlisteners.push(
      await listen<UpdateProgressPayload>('update-progress-event', (ev) => {
        updaterStore.applyProgress(ev.payload)
      }),
    )
    unlisteners.push(
      await listen<void>('smk://tray-hint', () => {
        notifyInfo('程序已最小化到托盘，可在托盘菜单中退出。')
      }),
    )
  })()

  onUnmounted(() => {
    for (const unlisten of unlisteners) {
      unlisten()
    }
  })
}
