import { computed, ref } from 'vue'
import { defineStore } from 'pinia'
import { isTauriRuntime } from '@/api/invoke'
import {
  cancelTask,
  deleteTask,
  listTasks,
  pauseTask,
  resumeTask,
  retryFailedTask,
  startTask,
} from '@/api/tasks'
import { notifyError } from '@/api/error'
import type { TaskLog, TaskProgress, TaskStateChanged, TaskSummary } from '@/api/types'

export interface TaskRuntimeState {
  summary: TaskSummary
  progress?: TaskProgress
  tpsHistory: number[]
  liveLogs: TaskLog[]
}

export const useTaskStore = defineStore('tasks', () => {
  const byId = ref<Record<string, TaskRuntimeState>>({})
  const order = ref<string[]>([])
  const loading = ref(false)

  const list = computed(() =>
    order.value.map((id) => byId.value[id]).filter((x): x is TaskRuntimeState => Boolean(x)),
  )

  const runningCount = computed(
    () =>
      list.value.filter(
        (t) => t.summary.state === 'running' || t.summary.state === 'pausing',
      ).length,
  )

  async function refresh(): Promise<void> {
    if (!isTauriRuntime()) return
    loading.value = true
    try {
      const rows = await listTasks()
      const nextMap: Record<string, TaskRuntimeState> = {}
      const nextOrder: string[] = []
      for (const row of rows) {
        const existing = byId.value[row.id]
        nextMap[row.id] = {
          summary: row,
          progress: existing?.progress,
          tpsHistory: existing?.tpsHistory ?? [],
          liveLogs: existing?.liveLogs ?? [],
        }
        nextOrder.push(row.id)
      }
      byId.value = nextMap
      order.value = nextOrder
    } catch (e) {
      notifyError(e)
    } finally {
      loading.value = false
    }
  }

  function applyProgress(p: TaskProgress): void {
    const entry = byId.value[p.taskId]
    if (!entry) return
    entry.progress = p
    entry.summary = {
      ...entry.summary,
      total: p.total,
      done: p.done,
      empty: p.empty,
      failed: p.failed,
      bytes: p.bytes,
    }
    entry.tpsHistory.push(p.tps)
    if (entry.tpsHistory.length > 60) {
      entry.tpsHistory.shift()
    }
  }

  function applyState(ev: TaskStateChanged): void {
    const entry = byId.value[ev.taskId]
    if (entry) {
      entry.summary = {
        ...entry.summary,
        state: ev.state,
        updatedAt: Date.now(),
      }
      if (ev.reason) {
        entry.liveLogs.push({
          taskId: ev.taskId,
          ts: Date.now(),
          level: 'info',
          msg: `状态变更：${ev.reason}`,
        })
      }
    } else {
      void refresh()
    }
  }

  function applyLog(log: TaskLog): void {
    const entry = byId.value[log.taskId]
    if (!entry) return
    entry.liveLogs.push(log)
    if (entry.liveLogs.length > 500) {
      entry.liveLogs.shift()
    }
  }

  async function start(id: string): Promise<void> {
    try {
      const updated = await startTask(id)
      const entry = byId.value[id]
      if (entry) entry.summary = updated
    } catch (e) {
      notifyError(e)
    }
  }

  async function pause(id: string): Promise<void> {
    try {
      const updated = await pauseTask(id)
      const entry = byId.value[id]
      if (entry) entry.summary = updated
    } catch (e) {
      notifyError(e)
    }
  }

  async function resume(id: string): Promise<void> {
    try {
      const updated = await resumeTask(id)
      const entry = byId.value[id]
      if (entry) entry.summary = updated
    } catch (e) {
      notifyError(e)
    }
  }

  async function cancel(id: string): Promise<void> {
    try {
      const updated = await cancelTask(id)
      const entry = byId.value[id]
      if (entry) entry.summary = updated
    } catch (e) {
      notifyError(e)
    }
  }

  async function retryFailed(id: string): Promise<void> {
    try {
      const updated = await retryFailedTask(id)
      const entry = byId.value[id]
      if (entry) entry.summary = updated
    } catch (e) {
      notifyError(e)
    }
  }

  async function remove(id: string, deleteData: boolean): Promise<void> {
    try {
      await deleteTask(id, deleteData)
      delete byId.value[id]
      order.value = order.value.filter((x) => x !== id)
    } catch (e) {
      notifyError(e)
    }
  }

  return {
    byId,
    order,
    list,
    loading,
    runningCount,
    refresh,
    applyProgress,
    applyState,
    applyLog,
    start,
    pause,
    resume,
    cancel,
    retryFailed,
    remove,
  }
})
