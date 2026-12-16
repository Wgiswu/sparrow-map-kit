<script setup lang="ts">
import { computed, h, nextTick, onBeforeUnmount, onMounted, ref, watch, type VNode } from 'vue'
import { useRouter } from 'vue-router'
import {
  NButton,
  NCheckbox,
  NCollapse,
  NCollapseItem,
  NDataTable,
  NEmpty,
  NInput,
  NModal,
  NProgress,
  NSelect,
  NSpace,
  NTag,
  NText,
  type DataTableColumns,
} from 'naive-ui'
import { useTaskStore, type TaskRuntimeState } from '@/stores/tasks'
import { useMapStore } from '@/stores/map'
import { useSettingsStore } from '@/stores/settings'
import { isTauriRuntime } from '@/api/invoke'
import { getDatasetInfo, getTaskDetail } from '@/api/tasks'
import { openPath } from '@/api/system'
import { notifyError, notifySuccess } from '@/api/error'
import type {
  LogLevel,
  MosaicExportSpec,
  TaskDetail,
  TaskState,
  TerrainExportSpec,
  TileTaskSpec,
} from '@/api/types'
import { formatBytes, formatCount, formatDuration, formatRate } from '@/utils/format'
import { countVertices } from '@/utils/area'
import SmkIcon from '@/components/common/SmkIcon.vue'

const router = useRouter()
const taskStore = useTaskStore()
const mapStore = useMapStore()
const settingsStore = useSettingsStore()

const selectedTaskId = ref<string | null>(null)
const detail = ref<TaskDetail | null>(null)
const detailLoading = ref(false)
const logLevelFilter = ref<'all' | LogLevel>('all')
const sparkCanvas = ref<HTMLCanvasElement | null>(null)

const searchText = ref('')
const stateFilter = ref<'all' | 'active' | 'paused' | 'done' | 'error'>('all')

const deleteModalOpen = ref(false)
const deleteTargetId = ref('')
const deleteWithData = ref(false)
const updatingConcurrency = ref(false)

const STATE_TAG: Record<
  TaskState,
  { label: string; type: 'info' | 'warning' | 'success' | 'error' | 'default' }
> = {
  created: { label: '已创建', type: 'default' },
  queued: { label: '排队中', type: 'info' },
  running: { label: '下载中', type: 'info' },
  pausing: { label: '暂停中', type: 'warning' },
  paused: { label: '已暂停', type: 'warning' },
  completed: { label: '已完成', type: 'success' },
  completedWithErrors: { label: '含错完成', type: 'warning' },
  failed: { label: '失败', type: 'error' },
  canceled: { label: '已取消', type: 'default' },
}

const maxRunningTasks = computed(() => settingsStore.settings.download.maxRunningTasks)

async function setConcurrencyMode(n: number): Promise<void> {
  if (maxRunningTasks.value === n) return
  updatingConcurrency.value = true
  try {
    if (isTauriRuntime()) {
      const ok = await settingsStore.patch({ download: { maxRunningTasks: n } })
      if (ok) {
        notifySuccess(n === 1 ? '已切换为顺序排队模式（1 任务）' : `已切换为 ${n} 任务并行调度`)
      }
    } else {
      settingsStore.settings = {
        ...settingsStore.settings,
        download: { ...settingsStore.settings.download, maxRunningTasks: n },
      }
      notifySuccess(n === 1 ? '已切换为顺序排队模式（1 任务）' : `已切换为 ${n} 任务并行调度`)
    }
  } finally {
    updatingConcurrency.value = false
  }
}

const taskStats = computed(() => {
  let active = 0
  let paused = 0
  let done = 0
  for (const t of taskStore.list) {
    const st = t.summary.state
    if (st === 'running' || st === 'queued' || st === 'pausing') active += 1
    else if (st === 'paused') paused += 1
    else if (st === 'completed' || st === 'completedWithErrors') done += 1
  }
  return { total: taskStore.list.length, active, paused, done }
})

const filteredList = computed(() => {
  const q = searchText.value.trim().toLowerCase()
  return taskStore.list.filter((t) => {
    if (q && !t.summary.name.toLowerCase().includes(q)) return false
    const st = t.summary.state
    if (stateFilter.value === 'active') return st === 'running' || st === 'queued' || st === 'pausing'
    if (stateFilter.value === 'paused') return st === 'paused'
    if (stateFilter.value === 'done') return st === 'completed'
    if (stateFilter.value === 'error') return st === 'completedWithErrors' || st === 'failed'
    return true
  })
})

async function selectTask(id: string): Promise<void> {
  selectedTaskId.value = id
  if (!isTauriRuntime()) {
    detail.value = null
    return
  }
  detailLoading.value = true
  try {
    detail.value = await getTaskDetail(id)
    await nextTick()
    drawSparkline()
  } catch (e) {
    notifyError(e)
  } finally {
    detailLoading.value = false
  }
}

function drawSparkline(): void {
  const canvas = sparkCanvas.value
  if (!canvas || !detail.value) return
  const ctx = canvas.getContext('2d')
  if (!ctx) return
  const hist = taskStore.byId[detail.value.summary.id]?.tpsHistory ?? []
  const w = canvas.width
  const h = canvas.height
  ctx.clearRect(0, 0, w, h)
  if (hist.length < 2) return
  const max = Math.max(1, ...hist)
  const accent = settingsStore.isDark ? '#60A5FA' : '#2563EB'

  ctx.beginPath()
  hist.forEach((v, idx) => {
    const x = (idx / (hist.length - 1)) * (w - 8) + 4
    const y = h - 6 - (v / max) * (h - 14)
    if (idx === 0) ctx.moveTo(x, y)
    else ctx.lineTo(x, y)
  })
  ctx.strokeStyle = accent
  ctx.lineWidth = 2
  ctx.stroke()

  ctx.lineTo(w - 4, h - 4)
  ctx.lineTo(4, h - 4)
  ctx.closePath()
  const grad = ctx.createLinearGradient(0, 0, 0, h)
  grad.addColorStop(0, settingsStore.isDark ? 'rgba(96, 165, 250, 0.28)' : 'rgba(37, 99, 235, 0.16)')
  grad.addColorStop(1, 'rgba(37, 99, 235, 0)')
  ctx.fillStyle = grad
  ctx.fill()
}

watch(
  () => (detail.value ? taskStore.byId[detail.value.summary.id]?.tpsHistory.length : 0),
  () => {
    drawSparkline()
  },
)

async function refreshSelectedDetailSilently(): Promise<void> {
  const id = selectedTaskId.value
  if (!id || !isTauriRuntime()) return
  try {
    const latest = await getTaskDetail(id)
    if (selectedTaskId.value === id) {
      detail.value = latest
    }
  } catch {
    // ignore transient poll errors
  }
}

let detailPollTimer: ReturnType<typeof setInterval> | null = null

const selectedTaskState = computed<TaskState | null>(() => {
  const id = selectedTaskId.value
  if (!id) return null
  return taskStore.byId[id]?.summary.state ?? detail.value?.summary.state ?? null
})

watch(selectedTaskState, (st, prev) => {
  if (st && prev && st !== prev && selectedTaskId.value) {
    void refreshSelectedDetailSilently()
  }
})

watch(
  () => filteredList.value,
  (list) => {
    if (!selectedTaskId.value && list.length > 0 && isTauriRuntime()) {
      const running = list.find((t) => t.summary.state === 'running') ?? list[0]
      if (running) void selectTask(running.summary.id)
    }
  },
)

const mergedLogs = computed(() => {
  if (!detail.value) return []
  const live = taskStore.byId[detail.value.summary.id]?.liveLogs ?? []
  const all = live.length > 0 ? live : detail.value.recentLogs
  if (logLevelFilter.value === 'all') return all
  return all.filter((l) => l.level === logLevelFilter.value)
})

async function copyLogs(): Promise<void> {
  const txt = mergedLogs.value
    .map((l) => `${new Date(l.ts).toISOString()} [${l.level}] ${l.msg}`)
    .join('\n')
  await navigator.clipboard.writeText(txt)
  notifySuccess('日志已复制到剪贴板')
}

function viewAreaOnMap(): void {
  if (!detail.value) return
  try {
    const spec = JSON.parse(detail.value.specJson) as TileTaskSpec
    if (spec.area) {
      const areaItem = {
        id: `task-${detail.value.summary.id}`,
        label: detail.value.summary.name,
        datum: spec.area.datum,
        geometry: spec.area.geometry,
        bufferTiles: spec.area.bufferTiles,
        visible: true,
        selected: true,
      }
      mapStore.setActiveArea(areaItem)
      mapStore.pendingFocusArea = areaItem
      void router.push('/map')
    }
  } catch (e) {
    notifyError(e)
  }
}

function promptDelete(id: string): void {
  deleteTargetId.value = id
  deleteWithData.value = false
  deleteModalOpen.value = true
}

async function confirmDelete(): Promise<void> {
  const target = deleteTargetId.value
  await taskStore.remove(target, deleteWithData.value)
  if (selectedTaskId.value === target) {
    selectedTaskId.value = null
    detail.value = null
  }
  deleteModalOpen.value = false
  notifySuccess('任务已删除')
}

const columns = computed<DataTableColumns<TaskRuntimeState>>(() => [
  {
    title: '任务名称',
    key: 'name',
    minWidth: 160,
    ellipsis: { tooltip: true },
    render: (row) =>
      h('div', { style: 'display: flex; align-items: center; gap: 6px; min-width: 0' }, [
        row.summary.kind === 'export'
          ? h(
              NTag,
              { size: 'tiny', bordered: false, type: 'info', class: 'smk-nowrap' },
              { default: () => '导出' },
            )
          : null,
        h(
          'span',
          {
            style: {
              fontWeight: selectedTaskId.value === row.summary.id ? '600' : '500',
              color:
                selectedTaskId.value === row.summary.id ? 'var(--smk-accent)' : 'var(--smk-text)',
              overflow: 'hidden',
              textOverflow: 'ellipsis',
              whiteSpace: 'nowrap',
            },
          },
          row.summary.name,
        ),
      ]),
  },
  {
    title: '状态',
    key: 'state',
    width: 86,
    render: (row) => {
      const cfg = STATE_TAG[row.summary.state]
      const label =
        row.summary.state === 'running' && row.summary.kind === 'export' ? '导出中' : cfg.label
      return h(
        NTag,
        { size: 'small', bordered: false, type: cfg.type, class: 'smk-nowrap' },
        { default: () => label },
      )
    },
  },
  {
    title: '进度',
    key: 'progress',
    width: 215,
    render: (row) => {
      const s = row.summary
      const pct = s.total > 0 ? Math.min(100, Math.round(((s.done + s.empty) / s.total) * 100)) : 0
      const emptyPart = s.empty > 0 ? ` · 空 ${formatCount(s.empty)}` : ''
      const progressStatus =
        s.state === 'completed'
          ? 'success'
          : s.state === 'failed'
            ? 'error'
            : s.state === 'completedWithErrors'
              ? 'warning'
              : 'default'
      return h('div', { style: 'display: flex; flex-direction: column; gap: 5px' }, [
        h('div', { style: 'display: flex; align-items: center; gap: 8px' }, [
          h(NProgress, {
            percentage: pct,
            showIndicator: false,
            height: 6,
            status: progressStatus,
            processing: s.state === 'running',
            style: 'flex: 1',
          }),
          h(
            'span',
            {
              class: 'smk-mono',
              style:
                'font-size: 11px; font-weight: 600; color: var(--smk-text-2); width: 34px; text-align: right',
            },
            `${pct}%`,
          ),
        ]),
        h(
          'div',
          { class: 'smk-mono', style: 'font-size: 10.5px; color: var(--smk-text-3)' },
          `${formatCount(s.done)}/${formatCount(s.total)}${emptyPart} · 错 ${formatCount(s.failed)}`,
        ),
      ])
    },
  },
  {
    title: '速率 / 剩余',
    key: 'speed',
    width: 138,
    render: (row) => {
      const s = row.summary
      const isTerminal =
        s.state === 'completed' ||
        s.state === 'completedWithErrors' ||
        s.state === 'failed' ||
        s.state === 'canceled'
      if (isTerminal) {
        return h('div', { class: 'smk-mono', style: 'font-size: 11px; line-height: 1.35' }, [
          h('div', { style: 'color: var(--smk-text-2)' }, s.bytes > 0 ? formatBytes(s.bytes) : '--'),
          h('div', { style: 'color: var(--smk-text-3)' }, STATE_TAG[s.state].label),
        ])
      }
      const p = row.progress
      if (!p) return h('span', { class: 'smk-mono', style: 'color: var(--smk-text-3)' }, '--')
      return h('div', { class: 'smk-mono', style: 'font-size: 11px; line-height: 1.35' }, [
        h('div', `${p.tps.toFixed(1)} 瓦片/s`),
        h('div', { style: 'color: var(--smk-text-3)' }, `${formatRate(p.bps)} · ${formatDuration(p.etaSecs)}`),
      ])
    },
  },
  {
    title: '操作',
    key: 'actions',
    width: 195,
    render: (row) => {
      const s = row.summary
      const btns: VNode[] = []
      if (s.state === 'created') {
        btns.push(
          h(
            NButton,
            {
              size: 'tiny',
              type: 'primary',
              class: 'smk-nowrap',
              onClick: (e: MouseEvent) => {
                e.stopPropagation()
                void taskStore.start(s.id)
              },
            },
            { default: () => '开始' },
          ),
        )
      } else if (s.state === 'running' || s.state === 'queued') {
        btns.push(
          h(
            NButton,
            {
              size: 'tiny',
              type: 'warning',
              secondary: true,
              class: 'smk-nowrap',
              onClick: (e: MouseEvent) => {
                e.stopPropagation()
                void taskStore.pause(s.id)
              },
            },
            { default: () => '暂停' },
          ),
        )
      } else if (s.state === 'paused') {
        btns.push(
          h(
            NButton,
            {
              size: 'tiny',
              type: 'primary',
              class: 'smk-nowrap',
              onClick: (e: MouseEvent) => {
                e.stopPropagation()
                void taskStore.resume(s.id)
              },
            },
            { default: () => '继续' },
          ),
        )
      } else if (s.state === 'completedWithErrors' || s.state === 'failed') {
        btns.push(
          h(
            NButton,
            {
              size: 'tiny',
              type: 'warning',
              secondary: true,
              class: 'smk-nowrap',
              onClick: (e: MouseEvent) => {
                e.stopPropagation()
                void taskStore.retryFailed(s.id)
              },
            },
            { default: () => '重试' },
          ),
        )
      }
      if (['created', 'queued', 'running', 'pausing', 'paused', 'failed'].includes(s.state)) {
        btns.push(
          h(
            NButton,
            {
              size: 'tiny',
              quaternary: true,
              class: 'smk-nowrap',
              onClick: (e: MouseEvent) => {
                e.stopPropagation()
                void taskStore.cancel(s.id)
              },
            },
            { default: () => '取消' },
          ),
        )
      }
      btns.push(
        h(
          NButton,
          {
            size: 'tiny',
            quaternary: true,
            type: 'error',
            class: 'smk-nowrap',
            onClick: (e: MouseEvent) => {
              e.stopPropagation()
              promptDelete(s.id)
            },
          },
          { default: () => '删除' },
        ),
      )
      return h(NSpace, { size: 4, wrap: false }, () => btns)
    },
  },
])

function rowProps(row: TaskRuntimeState) {
  return {
    style: 'cursor: pointer',
    onClick: () => {
      void selectTask(row.summary.id)
    },
  }
}

const detailSpec = computed<TileTaskSpec | null>(() => {
  if (!detail.value || detail.value.summary.kind !== 'tiles') return null
  try {
    return JSON.parse(detail.value.specJson) as TileTaskSpec
  } catch {
    return null
  }
})

const detailExportSpec = computed<MosaicExportSpec | null>(() => {
  if (!detail.value || detail.value.summary.kind !== 'export') return null
  try {
    const parsed = JSON.parse(detail.value.specJson) as Record<string, unknown>
    if (typeof parsed.outputPath === 'string') {
      return parsed as unknown as MosaicExportSpec
    }
    return null
  } catch {
    return null
  }
})

const detailTerrainSpec = computed<TerrainExportSpec | null>(() => {
  if (!detail.value || detail.value.summary.kind !== 'export') return null
  try {
    const parsed = JSON.parse(detail.value.specJson) as Record<string, unknown>
    if (typeof parsed.outputDir === 'string') {
      return parsed as unknown as TerrainExportSpec
    }
    return null
  } catch {
    return null
  }
})

const specAreaVertexCount = computed(() => {
  return detailSpec.value?.area ? countVertices(detailSpec.value.area.geometry) : 0
})

async function openTaskOutput(): Promise<void> {
  if (detailTerrainSpec.value?.outputDir) {
    try {
      await openPath(detailTerrainSpec.value.outputDir)
    } catch (e) {
      notifyError(e)
    }
    return
  }
  if (detailExportSpec.value?.outputPath) {
    try {
      await openPath(detailExportSpec.value.outputPath)
    } catch (e) {
      notifyError(e)
    }
    return
  }
  const dsId = detail.value?.summary.datasetId
  if (!dsId) return
  try {
    const ds = await getDatasetInfo(dsId)
    await openPath(ds.path)
  } catch (e) {
    notifyError(e)
  }
}

async function openExportParentDir(): Promise<void> {
  const p = detailExportSpec.value?.outputPath
  if (!p) return
  const idx = Math.max(p.lastIndexOf('\\'), p.lastIndexOf('/'))
  const dir = idx > 0 ? p.slice(0, idx) : p
  try {
    await openPath(dir)
  } catch (e) {
    notifyError(e)
  }
}

onMounted(async () => {
  if (isTauriRuntime()) {
    await taskStore.refresh()
    if (taskStore.list.length > 0 && !selectedTaskId.value) {
      const target = taskStore.list.find((t) => t.summary.state === 'running') ?? taskStore.list[0]
      if (target) void selectTask(target.summary.id)
    }
    detailPollTimer = setInterval(() => {
      const st = selectedTaskState.value
      if (st === 'running' || st === 'queued' || st === 'pausing') {
        void refreshSelectedDetailSilently()
      }
    }, 2000)
  }
})

onBeforeUnmount(() => {
  if (detailPollTimer) {
    clearInterval(detailPollTimer)
    detailPollTimer = null
  }
})
</script>

<template>
  <div class="smk-page" style="height: 100%; display: flex; flex-direction: column; overflow: hidden">
    <!-- 顶部栏 + 实时并发模式切换 -->
    <div class="smk-page-header" style="margin-bottom: 14px; flex-shrink: 0">
      <div>
        <h1 class="smk-page-title">任务中心</h1>
        <div class="smk-page-sub">
          按图源独立调度下载任务，支持多任务并行与自动排队、失败重跑及断点恢复
        </div>
      </div>

      <div style="display: flex; align-items: center; gap: 10px; flex-wrap: wrap">
        <!-- 实时调度策略切换器：3 任务并行 / 2 并行 / 1 顺序排队 -->
        <div
          class="smk-seg-track"
          style="grid-template-columns: repeat(3, auto); border: 1px solid var(--smk-border)"
        >
          <button
            v-for="opt in [
              { n: 3, label: '3 任务并行' },
              { n: 2, label: '2 并行' },
              { n: 1, label: '1 顺序排队' },
            ]"
            :key="opt.n"
            type="button"
            class="smk-seg-btn"
            :class="{ 'is-active': maxRunningTasks === opt.n }"
            :disabled="updatingConcurrency"
            @click="setConcurrencyMode(opt.n)"
          >
            {{ opt.label }}
          </button>
        </div>

        <NButton size="small" secondary :loading="taskStore.loading" @click="taskStore.refresh()">
          <template #icon><SmkIcon name="refresh" :size="14" /></template>
          刷新
        </NButton>
        <NButton size="small" type="primary" @click="router.push('/map')">
          <template #icon><SmkIcon name="plus" :size="14" /></template>
          新建下载
        </NButton>
      </div>
    </div>

    <!-- 极简单行水平 KPI 指标条 -->
    <div class="smk-stat-grid" style="flex-shrink: 0">
      <div class="smk-stat-card">
        <span class="smk-stat-label">全部任务</span>
        <span class="smk-stat-value smk-mono">{{ taskStats.total }}</span>
      </div>
      <div class="smk-stat-card">
        <span class="smk-stat-label">
          <span class="smk-stat-dot" />
          运行 / 排队
        </span>
        <span class="smk-stat-value smk-mono" style="color: var(--smk-accent)">
          {{ taskStats.active }}
        </span>
      </div>
      <div class="smk-stat-card">
        <span class="smk-stat-label">已暂停</span>
        <span class="smk-stat-value smk-mono">{{ taskStats.paused }}</span>
      </div>
      <div class="smk-stat-card">
        <span class="smk-stat-label">已完成</span>
        <span class="smk-stat-value smk-mono">{{ taskStats.done }}</span>
      </div>
    </div>

    <!-- 62% / 38% 左右分栏：任务表 + 停靠式详情检查器 -->
    <div
      style="
        flex: 1;
        min-height: 0;
        display: grid;
        grid-template-columns: 1.55fr 1fr;
        gap: 16px;
      "
    >
      <!-- 左栏：筛选条 + 任务数据表 -->
      <div
        class="smk-surface-card"
        style="display: flex; flex-direction: column; min-height: 0; overflow: hidden"
      >
        <div
          style="
            display: flex;
            align-items: center;
            justify-content: space-between;
            gap: 10px;
            margin-bottom: 12px;
            flex-wrap: wrap;
            flex-shrink: 0;
          "
        >
          <NSpace :size="6">
            <NButton
              v-for="opt in [
                { k: 'all', label: '全部' },
                { k: 'active', label: '进行中' },
                { k: 'paused', label: '已暂停' },
                { k: 'done', label: '已完成' },
                { k: 'error', label: '含错 / 失败' },
              ]"
              :key="opt.k"
              size="tiny"
              :type="stateFilter === opt.k ? 'primary' : 'default'"
              :secondary="stateFilter !== opt.k"
              @click="stateFilter = opt.k as typeof stateFilter"
            >
              {{ opt.label }}
            </NButton>
          </NSpace>
          <NInput
            v-model:value="searchText"
            size="small"
            placeholder="搜索任务名称…"
            clearable
            style="width: 210px"
          >
            <template #prefix>
              <SmkIcon name="search" :size="14" style="color: var(--smk-text-3)" />
            </template>
          </NInput>
        </div>

        <div style="flex: 1; min-height: 0; overflow: hidden">
          <NDataTable
            :columns="columns"
            :data="filteredList"
            :loading="taskStore.loading"
            :row-props="rowProps"
            size="small"
            flex-height
            style="height: 100%"
          />
        </div>
      </div>

      <!-- 右栏：停靠式任务详情检查器 -->
      <div
        class="smk-surface-card"
        style="display: flex; flex-direction: column; min-height: 0; overflow-y: auto"
      >
        <div v-if="detail" style="display: flex; flex-direction: column; gap: 12px">
          <div style="display: flex; align-items: flex-start; justify-content: space-between; gap: 10px">
            <div style="min-width: 0">
              <div style="font-size: 14px; font-weight: 700; color: var(--smk-text)">
                {{ detail.summary.name }}
              </div>
              <div class="smk-mono" style="font-size: 11px; color: var(--smk-text-3); margin-top: 2px">
                ID: {{ detail.summary.id }}
              </div>
            </div>
            <NTag
              size="small"
              :bordered="false"
              :type="STATE_TAG[detail.summary.state].type"
              class="smk-nowrap"
            >
              {{ STATE_TAG[detail.summary.state].label }}
            </NTag>
          </div>

          <NSpace :size="6" style="flex-wrap: wrap">
            <template v-if="detailSpec">
              <NTag size="tiny" :bordered="false" type="primary">
                {{ detailSpec.options?.storage === 'directory' ? '散文件 {z}/{x}/{y}' : 'MBTiles 单文件' }}
              </NTag>
              <NTag size="tiny" :bordered="false" class="smk-mono">
                格式：{{
                  detailSpec.options?.outputFormat === 'png'
                    ? 'PNG'
                    : detailSpec.options?.outputFormat === 'jpeg'
                      ? `JPG (${detailSpec.options.jpegQuality ?? 85})`
                      : detailSpec.options?.outputFormat === 'webp'
                        ? 'WebP'
                        : '原样'
                }}
              </NTag>
            </template>
            <template v-else-if="detailExportSpec">
              <NTag size="tiny" :bordered="false" type="info">
                {{
                  detailExportSpec.format === 'demCog' || detailExportSpec.format === 'demGeoTiff'
                    ? 'Float32 DEM 高程导出'
                    : '大图拼接导出'
                }}
              </NTag>
              <NTag size="tiny" :bordered="false" class="smk-mono">
                z{{ detailExportSpec.zoom }} · {{ detailExportSpec.format.toUpperCase() }}
              </NTag>
              <NTag v-if="detailExportSpec.correctGcj" size="tiny" :bordered="false" type="warning">
                GCJ-02 → WGS84 纠偏
              </NTag>
            </template>
            <template v-else-if="detailTerrainSpec">
              <NTag size="tiny" :bordered="false" type="info">Cesium 3D 地形</NTag>
              <NTag size="tiny" :bordered="false" class="smk-mono">
                z0–z{{ detailTerrainSpec.maxZoom }} · Quantized-Mesh 1.0
              </NTag>
              <NTag size="tiny" :bordered="false" class="smk-mono">
                误差 {{ detailTerrainSpec.maxErrorM }}m{{ detailTerrainSpec.includeNormals ? ' · 含法线' : '' }}
              </NTag>
            </template>
          </NSpace>

          <div
            v-if="detailExportSpec?.outputPath || detailTerrainSpec?.outputDir"
            class="smk-mono"
            style="
              font-size: 11px;
              color: var(--smk-text-2);
              padding: 6px 9px;
              background: var(--smk-surface-2);
              border: 1px solid var(--smk-border);
              border-radius: 7px;
              word-break: break-all;
            "
          >
            {{ detailTerrainSpec?.outputDir || detailExportSpec?.outputPath }}
          </div>

          <NSpace :size="8">
            <NButton v-if="detailSpec" size="tiny" type="primary" secondary @click="viewAreaOnMap">
              <template #icon><SmkIcon name="location" :size="13" /></template>
              在地图查看 ({{ specAreaVertexCount }} 点)
            </NButton>
            <NButton
              v-if="detailExportSpec?.outputPath"
              size="tiny"
              type="primary"
              secondary
              :disabled="detail.summary.state !== 'completed'"
              @click="openTaskOutput"
            >
              <template #icon><SmkIcon name="image" :size="13" /></template>
              打开导出文件
            </NButton>
            <NButton
              v-if="detailExportSpec?.outputPath"
              size="tiny"
              secondary
              @click="openExportParentDir"
            >
              <template #icon><SmkIcon name="folder" :size="13" /></template>
              打开所在文件夹
            </NButton>
            <NButton
              v-if="detailTerrainSpec?.outputDir"
              size="tiny"
              type="primary"
              secondary
              @click="openTaskOutput"
            >
              <template #icon><SmkIcon name="folder" :size="13" /></template>
              打开地形目录
            </NButton>
            <NButton
              v-if="detail.summary.datasetId && !detailTerrainSpec"
              size="tiny"
              secondary
              @click="openTaskOutput"
            >
              <template #icon><SmkIcon name="folder" :size="13" /></template>
              打开目录
            </NButton>
            <NButton
              v-if="detail.summary.datasetId"
              size="tiny"
              secondary
              @click="router.push('/datasets')"
            >
              <template #icon><SmkIcon name="datasets" :size="13" /></template>
              {{ detailTerrainSpec ? '在数据集页发布 Cesium 服务' : '预览离线数据集' }}
            </NButton>
          </NSpace>

          <div v-if="detail.perZoom.length > 0" class="smk-panel-card">
            <div class="smk-panel-title">
              <span>层级进度</span>
              <span class="smk-mono" style="font-size: 11px; color: var(--smk-text-3); font-weight: 500">
                {{ formatCount(detail.summary.done) }} / {{ formatCount(detail.summary.total) }} 瓦片
              </span>
            </div>
            <div style="display: flex; flex-direction: column; gap: 7px">
              <div
                v-for="zp in detail.perZoom"
                :key="zp.z"
                style="display: grid; grid-template-columns: 30px 1fr 94px; align-items: center; gap: 10px"
              >
                <span class="smk-mono" style="font-size: 11px; color: var(--smk-text-2); font-weight: 500">
                  z{{ zp.z }}
                </span>
                <NProgress
                  :percentage="zp.total > 0 ? Math.round((zp.done / zp.total) * 100) : 0"
                  :show-indicator="false"
                  :height="5"
                />
                <span
                  class="smk-mono"
                  style="font-size: 10.5px; color: var(--smk-text-3); text-align: right; white-space: nowrap"
                >
                  {{ formatCount(zp.done) }} / {{ formatCount(zp.total) }}
                </span>
              </div>
            </div>
          </div>

          <div class="smk-panel-card">
            <div class="smk-panel-title">实时下载速率趋势 (tiles/s)</div>
            <canvas
              ref="sparkCanvas"
              width="420"
              height="68"
              style="
                width: 100%;
                height: 68px;
                background: var(--smk-surface-2);
                border: 1px solid var(--smk-border);
                border-radius: 7px;
              "
            />
          </div>

          <div class="smk-panel-card">
            <div class="smk-panel-title">
              <span>运行日志</span>
              <NSpace align="center" :size="6">
                <NSelect
                  v-model:value="logLevelFilter"
                  size="tiny"
                  style="width: 88px"
                  :options="[
                    { label: '全部', value: 'all' },
                    { label: 'Info', value: 'info' },
                    { label: 'Warn', value: 'warn' },
                    { label: 'Error', value: 'error' },
                  ]"
                />
                <NButton size="tiny" secondary @click="copyLogs">复制</NButton>
              </NSpace>
            </div>
            <div
              class="smk-mono"
              style="
                max-height: 165px;
                overflow: auto;
                font-size: 11px;
                line-height: 1.5;
                padding: 8px 10px;
                background: var(--smk-surface-2);
                border: 1px solid var(--smk-border);
                border-radius: 7px;
              "
            >
              <div v-for="(l, idx) in mergedLogs" :key="idx">
                [{{ l.level }}] {{ l.msg }}
              </div>
              <div v-if="mergedLogs.length === 0" style="color: var(--smk-text-3)">暂无日志</div>
            </div>
          </div>

          <NCollapse>
            <NCollapseItem
              v-if="detail.failedSample.length > 0"
              :title="`失败瓦片样例 (${detail.failedSample.length})`"
              name="failed"
            >
              <div style="max-height: 140px; overflow: auto; font-size: 11.5px" class="smk-mono">
                <div v-for="f in detail.failedSample" :key="`${f.z}-${f.x}-${f.y}`">
                  {{ f.z }}/{{ f.x }}/{{ f.y }} (尝试 {{ f.attempts }} 次): {{ f.lastError }}
                </div>
              </div>
            </NCollapseItem>
            <NCollapseItem title="任务规格 JSON" name="spec">
              <pre
                class="smk-mono"
                style="
                  font-size: 10.5px;
                  overflow: auto;
                  max-height: 170px;
                  background: var(--smk-surface-2);
                  padding: 9px;
                  border-radius: 7px;
                  margin: 0;
                "
              >{{ detail.specJson }}</pre>
            </NCollapseItem>
          </NCollapse>
        </div>

        <div
          v-else
          style="
            flex: 1;
            display: flex;
            align-items: center;
            justify-content: center;
            padding: 24px;
          "
        >
          <NEmpty
            :description="
              detailLoading
                ? '正在加载任务详情…'
                : '点击左侧任意任务查看分级别进度、速率曲线与运行日志'
            "
          />
        </div>
      </div>
    </div>

    <NModal v-model:show="deleteModalOpen" preset="dialog" title="确认删除任务">
      <NSpace vertical>
        <NText>确定要删除该任务记录吗？</NText>
        <NCheckbox v-model:checked="deleteWithData">同时删除关联的离线数据文件 / 目录</NCheckbox>
      </NSpace>
      <template #action>
        <NButton @click="deleteModalOpen = false">取消</NButton>
        <NButton type="error" @click="confirmDelete">确认删除</NButton>
      </template>
    </NModal>
  </div>
</template>
