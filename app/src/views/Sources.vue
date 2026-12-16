<script setup lang="ts">
import { computed, h, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import {
  NButton,
  NDataTable,
  NEmpty,
  NForm,
  NFormItem,
  NInput,
  NInputNumber,
  NPopconfirm,
  NSelect,
  NSpace,
  NSwitch,
  NTag,
  type DataTableColumns,
} from 'naive-ui'
import { useSourcesStore } from '@/stores/sources'
import { isTauriRuntime } from '@/api/invoke'
import {
  deleteSource,
  getSourceToml,
  testSource,
  upsertSource,
} from '@/api/sources'
import { notifyError, notifySuccess } from '@/api/error'
import type { Datum, SourceInfo, SourceTestResult } from '@/api/types'
import { smkUrl } from '@/utils/smkUrl'
import { formatBytes } from '@/utils/format'
import SmkIcon from '@/components/common/SmkIcon.vue'

const sourcesStore = useSourcesStore()
const searchText = ref('')
const groupFilter = ref<string | null>(null)

const activeSourceId = ref<string | null>(null)
const isNewDraft = ref(false)
const editReadOnly = ref(false)
const editTab = ref<'form' | 'toml'>('form')
const tomlText = ref('')
const saving = ref(false)
const testing = ref(false)
const testResult = ref<SourceTestResult | null>(null)
const testPreviewUrl = ref('')

const formDraft = ref({
  id: '',
  name: '',
  group: '自定义',
  url: '',
  subdomains: '',
  datum: 'WGS84' as Datum,
  format: 'auto' as 'png' | 'jpeg' | 'webp' | 'auto',
  minZoom: 0,
  maxZoom: 18,
  concurrency: 16,
  qps: 0,
  notice: '',
})

const cmContainer = ref<HTMLDivElement | null>(null)
let cmView: { destroy: () => void } | null = null

const sourceStats = computed(() => {
  const total = sourcesStore.items.length
  const enabled = sourcesStore.items.filter((s) => s.enabled).length
  const favorite = sourcesStore.items.filter((s) => s.favorite).length
  const custom = sourcesStore.items.filter((s) => !s.builtin || s.overridden).length
  return { total, enabled, favorite, custom }
})

const groups = computed(() => Array.from(new Set(sourcesStore.items.map((s) => s.group))))

async function mountCodeMirror(): Promise<void> {
  if (!cmContainer.value) return
  destroyCodeMirror()
  const [{ EditorView }, { EditorState }, { StreamLanguage }, { toml }] = await Promise.all([
    import('@codemirror/view'),
    import('@codemirror/state'),
    import('@codemirror/language'),
    import('@codemirror/legacy-modes/mode/toml'),
  ])

  const state = EditorState.create({
    doc: tomlText.value,
    extensions: [
      StreamLanguage.define(toml),
      EditorState.readOnly.of(editReadOnly.value),
      EditorView.updateListener.of((update) => {
        if (update.docChanged) {
          tomlText.value = update.state.doc.toString()
        }
      }),
    ],
  })
  cmView = new EditorView({
    state,
    parent: cmContainer.value,
  })
}

function destroyCodeMirror(): void {
  cmView?.destroy()
  cmView = null
}

watch([editTab, tomlText], async ([tab]) => {
  if (tab === 'toml' && (activeSourceId.value || isNewDraft.value)) {
    await nextTick()
    if (!cmView) {
      void mountCodeMirror()
    }
  } else if (tab !== 'toml') {
    destroyCodeMirror()
  }
})

function buildTomlFromForm(): string {
  const f = formDraft.value
  const subs = f.subdomains
    .split(',')
    .map((s) => s.trim())
    .filter(Boolean)
  const lines = [
    `id = ${JSON.stringify(f.id)}`,
    `name = ${JSON.stringify(f.name)}`,
    `group = ${JSON.stringify(f.group)}`,
    `url = ${JSON.stringify(f.url)}`,
    ...(subs.length > 0 ? [`subdomains = ${JSON.stringify(subs)}`] : []),
    `datum = ${JSON.stringify(f.datum)}`,
    `format = ${JSON.stringify(f.format)}`,
    `zoom = [${f.minZoom}, ${f.maxZoom}]`,
    ...(f.notice ? [`notice = ${JSON.stringify(f.notice)}`] : []),
    '',
    '[limits]',
    `concurrency = ${f.concurrency}`,
    `qps = ${f.qps}`,
  ]
  return lines.join('\n')
}

function syncFormFromToml(raw: string): void {
  const str = (key: string): string => {
    const m = raw.match(new RegExp(`^${key}\\s*=\\s*"([^"]*)"`, 'm'))
    return m?.[1] ?? ''
  }
  formDraft.value.id = str('id')
  formDraft.value.name = str('name')
  formDraft.value.group = str('group') || '自定义'
  formDraft.value.url = str('url')
  formDraft.value.notice = str('notice')
  const d = str('datum')
  if (d === 'WGS84' || d === 'GCJ02' || d === 'BD09' || d === 'CGCS2000') {
    formDraft.value.datum = d
  }
  const fmt = str('format')
  if (fmt === 'png' || fmt === 'jpeg' || fmt === 'webp' || fmt === 'auto') {
    formDraft.value.format = fmt
  }
  const zm = raw.match(/^zoom\s*=\s*\[\s*(\d+)\s*,\s*(\d+)\s*\]/m)
  if (zm) {
    formDraft.value.minZoom = Number(zm[1])
    formDraft.value.maxZoom = Number(zm[2])
  }
  const sm = raw.match(/^subdomains\s*=\s*\[([^\]]*)\]/m)
  if (sm?.[1]) {
    formDraft.value.subdomains = sm[1]
      .split(',')
      .map((s) => s.replaceAll('"', '').trim())
      .filter(Boolean)
      .join(', ')
  } else {
    formDraft.value.subdomains = ''
  }
  const cm = raw.match(/^concurrency\s*=\s*(\d+)/m)
  formDraft.value.concurrency = cm ? Number(cm[1]) : 16
  const qm = raw.match(/^qps\s*=\s*(\d+)/m)
  formDraft.value.qps = qm ? Number(qm[1]) : 0
}

function syncFormFromSourceInfo(src: SourceInfo): void {
  formDraft.value = {
    id: src.id,
    name: src.name,
    group: src.group,
    url: `smk://live/${src.id}/{z}/{x}/{y}`,
    subdomains: '',
    datum: src.datum,
    format: src.format,
    minZoom: src.zoom[0],
    maxZoom: src.zoom[1],
    concurrency: src.limits.concurrency,
    qps: src.limits.qps,
    notice: src.notice,
  }
  tomlText.value = buildTomlFromForm()
}

function onTabChange(val: 'form' | 'toml'): void {
  if (val === 'toml' && !editReadOnly.value) {
    tomlText.value = buildTomlFromForm()
  } else if (val === 'form') {
    syncFormFromToml(tomlText.value)
  }
  destroyCodeMirror()
  editTab.value = val
  if (val === 'toml') {
    void nextTick().then(() => mountCodeMirror())
  }
}

async function openEditor(src: SourceInfo, copyAsCustom = false): Promise<void> {
  testResult.value = null
  testPreviewUrl.value = ''
  isNewDraft.value = copyAsCustom
  activeSourceId.value = src.id
  destroyCodeMirror()

  if (!isTauriRuntime()) {
    syncFormFromSourceInfo(src)
    if (copyAsCustom) {
      formDraft.value.id = `${src.id}-custom`
      formDraft.value.name = `${src.name} (自定义)`
      tomlText.value = buildTomlFromForm()
      editReadOnly.value = false
    } else {
      editReadOnly.value = src.builtin && !src.overridden
    }
    if (editTab.value === 'toml') {
      await nextTick()
      void mountCodeMirror()
    }
    return
  }

  try {
    let raw = await getSourceToml(src.id)
    if (copyAsCustom) {
      raw = raw
        .replace(/^id\s*=\s*"([^"]*)"/m, `id = "$1-custom"`)
        .replace(/^name\s*=\s*"([^"]*)"/m, `name = "$1 (自定义)"`)
      editReadOnly.value = false
    } else {
      editReadOnly.value = src.builtin && !src.overridden
    }
    tomlText.value = raw
    syncFormFromToml(raw)
    if (editTab.value === 'toml') {
      await nextTick()
      void mountCodeMirror()
    }
  } catch (e) {
    notifyError(e)
  }
}

function openNewSource(): void {
  testResult.value = null
  testPreviewUrl.value = ''
  activeSourceId.value = null
  isNewDraft.value = true
  editReadOnly.value = false
  destroyCodeMirror()
  formDraft.value = {
    id: 'my-custom-source',
    name: '自定义图源',
    group: '自定义',
    url: 'https://example.com/{z}/{x}/{y}.png',
    subdomains: '',
    datum: 'WGS84',
    format: 'png',
    minZoom: 0,
    maxZoom: 18,
    concurrency: 16,
    qps: 0,
    notice: '',
  }
  tomlText.value = buildTomlFromForm()
  editTab.value = 'form'
}

async function saveSource(): Promise<void> {
  if (!isTauriRuntime()) {
    notifyError(new Error('保存图源模板需要在桌面端窗口中进行'))
    return
  }
  saving.value = true
  try {
    const payload = editTab.value === 'form' ? buildTomlFromForm() : tomlText.value
    await upsertSource(payload)
    notifySuccess('图源已保存')
    isNewDraft.value = false
    await sourcesStore.refresh()
  } catch (e) {
    notifyError(e)
  } finally {
    saving.value = false
  }
}

async function runSourceTest(id: string): Promise<void> {
  if (!isTauriRuntime()) {
    notifyError(new Error('图源连通性探测需要在桌面端窗口中进行'))
    return
  }
  testing.value = true
  testResult.value = null
  try {
    const z = id === 'osm-standard' ? 3 : 10
    const x = id === 'osm-standard' ? 6 : 843
    const y = id === 'osm-standard' ? 3 : 388
    testResult.value = await testSource(id, z, x, y)
    testPreviewUrl.value = smkUrl(`/live/${id}/${z}/${x}/${y}`)
  } catch (e) {
    notifyError(e)
  } finally {
    testing.value = false
  }
}

async function removeSource(id: string): Promise<void> {
  try {
    await deleteSource(id)
    notifySuccess('图源已删除/重置')
    if (activeSourceId.value === id) {
      activeSourceId.value = null
    }
    await sourcesStore.refresh()
  } catch (e) {
    notifyError(e)
  }
}

const filtered = computed(() => {
  const q = searchText.value.trim().toLowerCase()
  return sourcesStore.items.filter((s) => {
    if (groupFilter.value && s.group !== groupFilter.value) return false
    if (!q) return true
    return (
      s.name.toLowerCase().includes(q) ||
      s.id.toLowerCase().includes(q) ||
      s.group.toLowerCase().includes(q)
    )
  })
})

const columns = computed<DataTableColumns<SourceInfo>>(() => [
  {
    title: '图源名称',
    key: 'name',
    minWidth: 165,
    render: (row) =>
      h(NSpace, { size: 6, align: 'center', wrap: false }, () => [
        h(
          'span',
          {
            style: {
              fontWeight: activeSourceId.value === row.id ? '600' : '500',
              color: activeSourceId.value === row.id ? 'var(--smk-accent)' : 'var(--smk-text)',
            },
          },
          row.name,
        ),
        h(
          NTag,
          { size: 'tiny', bordered: false, type: row.builtin ? 'info' : 'success', class: 'smk-nowrap' },
          { default: () => (row.builtin ? '内置' : '自定义') },
        ),
        row.overridden
          ? h(NTag, { size: 'tiny', bordered: false, type: 'warning', class: 'smk-nowrap' }, { default: () => '已覆盖' })
          : null,
      ]),
  },
  { title: '分组', key: 'group', width: 96 },
  {
    title: '基准',
    key: 'datum',
    width: 82,
    render: (row) => h(NTag, { size: 'tiny', bordered: false, class: 'smk-mono' }, { default: () => row.datum }),
  },
  {
    title: '级别',
    key: 'zoom',
    width: 78,
    render: (row) => h('span', { class: 'smk-mono' }, `z${row.zoom[0]}-${row.zoom[1]}`),
  },
  {
    title: '启用',
    key: 'enabled',
    width: 66,
    render: (row) =>
      h(
        'div',
        { onClick: (e: MouseEvent) => e.stopPropagation() },
        [
          h(NSwitch, {
            size: 'small',
            value: row.enabled,
            'onUpdate:value': (v: boolean) => sourcesStore.toggleEnabled(row.id, v),
          }),
        ],
      ),
  },
  {
    title: '收藏',
    key: 'favorite',
    width: 56,
    render: (row) =>
      h(
        NButton,
        {
          text: true,
          style: { color: row.favorite ? '#D97706' : 'var(--smk-text-3)' },
          onClick: (e: MouseEvent) => {
            e.stopPropagation()
            void sourcesStore.toggleFavorite(row.id, !row.favorite)
          },
        },
        { default: () => h(SmkIcon, { name: row.favorite ? 'star-filled' : 'star', size: 15 }) },
      ),
  },
  {
    title: '操作',
    key: 'actions',
    width: 136,
    render: (row) =>
      h(NSpace, { size: 4, wrap: false }, () => [
        h(
          NButton,
          {
            size: 'tiny',
            quaternary: true,
            class: 'smk-nowrap',
            onClick: (e: MouseEvent) => {
              e.stopPropagation()
              void openEditor(row, true)
            },
          },
          { default: () => '复制' },
        ),
        !row.builtin || row.overridden
          ? h(
              NPopconfirm,
              { onPositiveClick: () => removeSource(row.id) },
              {
                trigger: () =>
                  h(
                    NButton,
                    {
                      size: 'tiny',
                      quaternary: true,
                      type: 'error',
                      class: 'smk-nowrap',
                      onClick: (e: MouseEvent) => e.stopPropagation(),
                    },
                    { default: () => '删除' },
                  ),
                default: () => '确认删除该自定义图源吗？',
              },
            )
          : null,
      ]),
  },
])

function rowProps(row: SourceInfo) {
  return {
    style: 'cursor: pointer',
    onClick: () => {
      void openEditor(row, false)
    },
  }
}

onMounted(async () => {
  if (isTauriRuntime()) {
    await sourcesStore.refresh()
  }
  const first = sourcesStore.items[0]
  if (first && !activeSourceId.value) {
    void openEditor(first, false)
  }
})

onBeforeUnmount(() => {
  destroyCodeMirror()
})
</script>

<template>
  <div class="smk-page" style="height: 100%; display: flex; flex-direction: column; overflow: hidden">
    <div class="smk-page-header" style="margin-bottom: 14px; flex-shrink: 0">
      <div>
        <h1 class="smk-page-title">图源管理</h1>
        <div class="smk-page-sub">管理内置国内/全球瓦片图源与自定义 TOML 模板，支持实时瓦片连通性探测</div>
      </div>
      <NSpace>
        <NButton size="small" secondary :loading="sourcesStore.loading" @click="sourcesStore.refresh()">
          <template #icon><SmkIcon name="refresh" :size="14" /></template>
          刷新
        </NButton>
        <NButton size="small" type="primary" @click="openNewSource">
          <template #icon><SmkIcon name="plus" :size="14" /></template>
          新建图源
        </NButton>
      </NSpace>
    </div>

    <!-- 极简单行水平 KPI 指标条 -->
    <div class="smk-stat-grid" style="flex-shrink: 0">
      <div class="smk-stat-card">
        <span class="smk-stat-label">全部图源</span>
        <span class="smk-stat-value smk-mono">{{ sourceStats.total }}</span>
      </div>
      <div class="smk-stat-card">
        <span class="smk-stat-label">
          <span class="smk-stat-dot" />
          已启用
        </span>
        <span class="smk-stat-value smk-mono" style="color: var(--smk-accent)">
          {{ sourceStats.enabled }}
        </span>
      </div>
      <div class="smk-stat-card">
        <span class="smk-stat-label">已收藏</span>
        <span class="smk-stat-value smk-mono">{{ sourceStats.favorite }}</span>
      </div>
      <div class="smk-stat-card">
        <span class="smk-stat-label">自定义 / 已覆盖</span>
        <span class="smk-stat-value smk-mono">{{ sourceStats.custom }}</span>
      </div>
    </div>

    <!-- 60% / 40% 左右分栏 -->
    <div
      style="
        flex: 1;
        min-height: 0;
        display: grid;
        grid-template-columns: 1.45fr 1fr;
        gap: 16px;
      "
    >
      <!-- 左侧图源表 -->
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
            margin-bottom: 10px;
            flex-wrap: wrap;
            flex-shrink: 0;
          "
        >
          <NSpace :size="5">
            <NButton
              size="tiny"
              :type="groupFilter === null ? 'primary' : 'default'"
              :secondary="groupFilter !== null"
              @click="groupFilter = null"
            >
              全部
            </NButton>
            <NButton
              v-for="g in groups"
              :key="g"
              size="tiny"
              :type="groupFilter === g ? 'primary' : 'default'"
              :secondary="groupFilter !== g"
              @click="groupFilter = g"
            >
              {{ g }}
            </NButton>
          </NSpace>

          <NInput
            v-model:value="searchText"
            size="small"
            placeholder="搜索名称或 ID…"
            clearable
            style="width: 195px"
          >
            <template #prefix>
              <SmkIcon name="search" :size="14" style="color: var(--smk-text-3)" />
            </template>
          </NInput>
        </div>

        <div style="flex: 1; min-height: 0; overflow: hidden">
          <NDataTable
            :columns="columns"
            :data="filtered"
            :loading="sourcesStore.loading"
            :row-props="rowProps"
            size="small"
            flex-height
            style="height: 100%"
          />
        </div>
      </div>

      <!-- 右侧停靠式编辑器与连通性探测 -->
      <div
        class="smk-surface-card"
        style="display: flex; flex-direction: column; min-height: 0; overflow-y: auto"
      >
        <div v-if="activeSourceId || isNewDraft" style="display: flex; flex-direction: column; gap: 12px">
          <div style="display: flex; align-items: center; justify-content: space-between; gap: 8px">
            <div style="min-width: 0">
              <div style="font-size: 14px; font-weight: 700; color: var(--smk-text)">
                {{ isNewDraft ? '新建 / 复制自定义图源' : formDraft.name || activeSourceId }}
              </div>
              <div class="smk-mono" style="font-size: 11px; color: var(--smk-text-3)">
                {{ editReadOnly ? '内置只读（点击“复制”可自定义覆盖）' : '可编辑并持久化至本地图源目录' }}
              </div>
            </div>

            <div class="smk-seg-track" style="grid-template-columns: 1fr 1fr; flex-shrink: 0">
              <button
                type="button"
                class="smk-seg-btn"
                :class="{ 'is-active': editTab === 'form' }"
                @click="onTabChange('form')"
              >
                表单
              </button>
              <button
                type="button"
                class="smk-seg-btn"
                :class="{ 'is-active': editTab === 'toml' }"
                @click="onTabChange('toml')"
              >
                TOML
              </button>
            </div>
          </div>

          <NForm
            v-if="editTab === 'form'"
            label-placement="left"
            label-width="96"
            :disabled="editReadOnly"
            size="small"
            :show-feedback="false"
            style="display: flex; flex-direction: column; gap: 8px"
          >
            <NFormItem label="图源 ID"><NInput v-model:value="formDraft.id" /></NFormItem>
            <NFormItem label="显示名称"><NInput v-model:value="formDraft.name" /></NFormItem>
            <NFormItem label="分组名称"><NInput v-model:value="formDraft.group" /></NFormItem>
            <NFormItem label="URL 模板"><NInput v-model:value="formDraft.url" /></NFormItem>
            <NFormItem label="子域名 (逗号)"><NInput v-model:value="formDraft.subdomains" /></NFormItem>
            <NFormItem label="坐标基准">
              <NSelect
                v-model:value="formDraft.datum"
                :options="[
                  { label: 'WGS84', value: 'WGS84' },
                  { label: 'GCJ02', value: 'GCJ02' },
                  { label: 'BD09', value: 'BD09' },
                  { label: 'CGCS2000', value: 'CGCS2000' },
                ]"
              />
            </NFormItem>
            <NFormItem label="级别范围">
              <NSpace>
                <NInputNumber v-model:value="formDraft.minZoom" :min="0" :max="24" style="width: 100px" />
                <NInputNumber v-model:value="formDraft.maxZoom" :min="0" :max="24" style="width: 100px" />
              </NSpace>
            </NFormItem>
            <NFormItem label="并发 / QPS">
              <NSpace>
                <NInputNumber v-model:value="formDraft.concurrency" :min="1" :max="256" style="width: 100px" />
                <NInputNumber v-model:value="formDraft.qps" :min="0" :max="1000" style="width: 100px" />
              </NSpace>
            </NFormItem>
          </NForm>

          <div
            v-else
            ref="cmContainer"
            class="smk-mono"
            style="
              border: 1px solid var(--smk-border);
              border-radius: 8px;
              min-height: 240px;
              max-height: 310px;
              overflow: auto;
              background: var(--smk-surface-2);
              font-size: 12px;
            "
          />

          <NSpace>
            <NButton v-if="!editReadOnly" size="small" type="primary" :loading="saving" @click="saveSource">
              保存图源
            </NButton>
            <NButton
              v-if="formDraft.id"
              size="small"
              secondary
              :loading="testing"
              @click="runSourceTest(formDraft.id)"
            >
              <template #icon><SmkIcon name="zap" :size="13" /></template>
              测试连通性
            </NButton>
          </NSpace>

          <!-- 连通性测试结果卡片（严格内边距约束，缩略图不越界） -->
          <div
            v-if="testResult"
            style="
              padding: 12px;
              border-radius: 10px;
              background: var(--smk-surface-2);
              border: 1px solid var(--smk-border);
              display: flex;
              gap: 12px;
              align-items: flex-start;
            "
          >
            <img
              v-if="testPreviewUrl"
              :src="testPreviewUrl"
              alt="瓦片探测缩略图"
              style="
                width: 88px;
                height: 88px;
                border-radius: 8px;
                border: 1px solid var(--smk-border-strong);
                object-fit: cover;
                flex-shrink: 0;
              "
            />
            <div style="min-width: 0; flex: 1">
              <NSpace align="center" :size="6" class="smk-mono">
                <NTag size="small" type="success" :bordered="false">HTTP {{ testResult.status }}</NTag>
                <span style="font-size: 12px; font-weight: 600">{{ testResult.millis }} ms</span>
                <span style="font-size: 11.5px; color: var(--smk-text-3)">
                  {{ formatBytes(testResult.bytes) }} · {{ testResult.format ?? '-' }}
                </span>
              </NSpace>
              <div
                class="smk-mono"
                style="
                  font-size: 10.5px;
                  margin-top: 6px;
                  word-break: break-all;
                  color: var(--smk-text-3);
                  line-height: 1.45;
                "
              >
                {{ testResult.url }}
              </div>
            </div>
          </div>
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
          <NEmpty description="点击左侧图源查看参数、编辑 TOML 模板或测试连通性" />
        </div>
      </div>
    </div>
  </div>
</template>
