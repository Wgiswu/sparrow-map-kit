<script setup lang="ts">
import { onMounted, reactive, ref, watch } from 'vue'
import {
  NButton,
  NCard,
  NForm,
  NFormItem,
  NInput,
  NInputNumber,
  NModal,
  NSelect,
  NSpace,
  NSwitch,
  NTag,
  NText,
} from 'naive-ui'
import { open as openDialog } from '@tauri-apps/plugin-dialog'
import { relaunch } from '@tauri-apps/plugin-process'
import { useDebounceFn } from '@vueuse/core'
import { useSettingsStore } from '@/stores/settings'
import { isTauriRuntime } from '@/api/invoke'
import {
  deleteCredential,
  getCredentialStatus,
  setCredential,
  setWorkspace,
  testProxy,
} from '@/api/settings'
import { getAppInfo, openPath } from '@/api/system'
import { notifyError, notifySuccess } from '@/api/error'
import type { CredentialStatus, ProxyMode, ThemeMode } from '@/api/types'
import SmkIcon from '@/components/common/SmkIcon.vue'

const settingsStore = useSettingsStore()

const workspaceDir = ref('')
const logDir = ref('')
const needRestart = ref(false)
const creds = ref<CredentialStatus[]>([])
const proxyTesting = ref(false)
const proxyResult = ref<string>('')

const credModalOpen = ref(false)
const credModalName = ref('')
const credModalSecret = ref('')

const form = reactive({
  theme: 'light' as ThemeMode,
  closeToTray: true,
  autoCheckUpdate: true,
  proxyMode: 'system' as ProxyMode,
  proxyUrl: '',
  userAgent: '',
  connectTimeoutMs: 5000,
  requestTimeoutMs: 20000,
  maxRunningTasks: 3,
  serverPort: 0,
  serverLan: false,
  serverAutoStart: false,
  exportMemoryBudgetMb: 512,
  previewCacheMb: 64,
  logLevel: 'info' as 'debug' | 'info' | 'warn',
})

function syncFromStore(): void {
  const s = settingsStore.settings
  form.theme = s.ui.theme
  form.closeToTray = s.ui.closeToTray
  form.autoCheckUpdate = s.ui.autoCheckUpdate
  form.proxyMode = s.net.proxy.mode
  form.proxyUrl = s.net.proxy.url
  form.userAgent = s.net.userAgent
  form.connectTimeoutMs = s.net.connectTimeoutMs
  form.requestTimeoutMs = s.net.requestTimeoutMs
  form.maxRunningTasks = s.download.maxRunningTasks
  form.serverPort = s.server.port
  form.serverLan = s.server.lan
  form.serverAutoStart = s.server.autoStart
  form.exportMemoryBudgetMb = s.export.memoryBudgetMb
  form.previewCacheMb = s.preview.cacheMb
  form.logLevel = s.log.level
}

const saveDebounced = useDebounceFn(async () => {
  if (!isTauriRuntime()) {
    settingsStore.settings = {
      ...settingsStore.settings,
      ui: {
        ...settingsStore.settings.ui,
        theme: form.theme,
        closeToTray: form.closeToTray,
        autoCheckUpdate: form.autoCheckUpdate,
      },
      download: {
        ...settingsStore.settings.download,
        maxRunningTasks: form.maxRunningTasks,
      },
      server: {
        port: form.serverPort,
        lan: form.serverLan,
        autoStart: form.serverAutoStart,
      },
      export: {
        memoryBudgetMb: form.exportMemoryBudgetMb,
      },
    }
    return
  }
  const ok = await settingsStore.patch({
    ui: {
      theme: form.theme,
      closeToTray: form.closeToTray,
      autoCheckUpdate: form.autoCheckUpdate,
    },
    net: {
      proxy: { mode: form.proxyMode, url: form.proxyUrl },
      userAgent: form.userAgent,
      connectTimeoutMs: form.connectTimeoutMs,
      requestTimeoutMs: form.requestTimeoutMs,
    },
    download: {
      maxRunningTasks: form.maxRunningTasks,
    },
    server: {
      port: form.serverPort,
      lan: form.serverLan,
      autoStart: form.serverAutoStart,
    },
    export: {
      memoryBudgetMb: form.exportMemoryBudgetMb,
    },
    preview: { cacheMb: form.previewCacheMb },
    log: { level: form.logLevel },
  })
  if (ok) {
    notifySuccess('设置已保存')
  }
}, 300)

const readyToWatch = ref(false)
watch(
  form,
  () => {
    if (readyToWatch.value) {
      saveDebounced()
    }
  },
  { deep: true },
)

async function refreshCreds(): Promise<void> {
  if (!isTauriRuntime()) return
  try {
    creds.value = await getCredentialStatus()
  } catch (e) {
    notifyError(e)
  }
}

async function pickWorkspace(): Promise<void> {
  try {
    const selected = await openDialog({
      directory: true,
      multiple: false,
      defaultPath: workspaceDir.value || undefined,
    })
    if (typeof selected === 'string' && selected) {
      await setWorkspace(selected)
      workspaceDir.value = selected
      needRestart.value = true
      notifySuccess('工作区路径已更新，重启后生效')
    }
  } catch (e) {
    notifyError(e)
  }
}

async function restartApp(): Promise<void> {
  try {
    await relaunch()
  } catch (e) {
    notifyError(e)
  }
}

async function runProxyTest(): Promise<void> {
  proxyTesting.value = true
  proxyResult.value = ''
  try {
    const res = await testProxy()
    proxyResult.value = res.ok
      ? `连通正常（${res.millis} ms）`
      : `连接失败（${res.millis} ms）：${res.error ?? '未知错误'}`
  } catch (e) {
    notifyError(e)
  } finally {
    proxyTesting.value = false
  }
}

function openCredModal(name: string): void {
  credModalName.value = name
  credModalSecret.value = ''
  credModalOpen.value = true
}

async function submitCred(): Promise<void> {
  try {
    await setCredential(credModalName.value, credModalSecret.value)
    credModalOpen.value = false
    notifySuccess(`凭据 ${credModalName.value} 已保存`)
    await refreshCreds()
  } catch (e) {
    notifyError(e)
  }
}

async function removeCred(name: string): Promise<void> {
  try {
    await deleteCredential(name)
    notifySuccess(`凭据 ${name} 已删除`)
    await refreshCreds()
  } catch (e) {
    notifyError(e)
  }
}

const CRED_LABELS: Record<string, string> = {
  tianditu: '天地图 API Key (tk)',
  amap_web: '高德 Web 服务 Key',
  cds: 'Copernicus CDS 访问令牌',
  earthdata: 'NASA Earthdata 令牌',
}

onMounted(async () => {
  if (isTauriRuntime()) {
    await settingsStore.load()
    try {
      const info = await getAppInfo()
      workspaceDir.value = info.workspaceDir
      logDir.value = info.logDir
    } catch {
      // ignore
    }
    await refreshCreds()
  }
  syncFromStore()
  readyToWatch.value = true
})
</script>

<template>
  <div class="smk-page">
    <div class="smk-settings-column">
      <div class="smk-page-header" style="margin-bottom: 18px">
        <div>
          <h1 class="smk-page-title">系统设置</h1>
          <div class="smk-page-sub">配置工作区路径、外观主题、代理与任务调度策略（修改自动保存）</div>
        </div>
      </div>

      <div class="smk-settings-stack">
        <!-- ① 常规与工作区 -->
        <NCard size="small">
          <template #header>
            <span class="smk-card-head">
              <SmkIcon name="settings" :size="15" style="color: var(--smk-accent)" />
              <span>常规与工作区</span>
            </span>
          </template>
          <NForm label-placement="left" label-width="132" size="small" :show-feedback="false" class="smk-form-stack">
            <NFormItem label="工作区目录">
              <NSpace align="center" style="width: 100%">
                <NText code>{{ workspaceDir || '默认工作区' }}</NText>
                <NButton size="tiny" secondary @click="pickWorkspace">
                  <template #icon><SmkIcon name="folder" :size="13" /></template>
                  更改…
                </NButton>
                <NButton v-if="needRestart" size="tiny" type="warning" @click="restartApp">
                  立即重启生效
                </NButton>
              </NSpace>
            </NFormItem>
            <NFormItem label="界面主题">
              <NSelect
                v-model:value="form.theme"
                style="width: 240px"
                :options="[
                  { label: '浅色工作室（默认）', value: 'light' },
                  { label: '深色暗夜', value: 'dark' },
                  { label: '跟随系统', value: 'system' },
                ]"
              />
            </NFormItem>
            <NFormItem label="关闭主窗口时">
              <NSpace align="center">
                <NSwitch v-model:value="form.closeToTray" />
                <NText depth="3">{{ form.closeToTray ? '最小化到系统托盘' : '直接退出程序' }}</NText>
              </NSpace>
            </NFormItem>
            <NFormItem label="自动检查更新">
              <NSpace align="center">
                <NSwitch v-model:value="form.autoCheckUpdate" />
                <NText depth="3">
                  {{ form.autoCheckUpdate ? '启动时后台静默检查新版本（有新版时提示）' : '仅在「关于」页面手动检查' }}
                </NText>
              </NSpace>
            </NFormItem>
          </NForm>
        </NCard>

        <!-- ② 智能下载与防封保护 -->
        <NCard size="small">
          <template #header>
            <span class="smk-card-head">
              <SmkIcon name="zap" :size="15" style="color: var(--smk-accent)" />
              <span>智能下载与防封保护</span>
            </span>
          </template>
          <div class="smk-form-stack">
            <div class="smk-info-banner">
              <div style="display: flex; align-items: center; gap: 6px; margin-bottom: 4px">
                <strong style="color: var(--smk-text)">单任务并发已由防封引擎全自动托管</strong>
                <NTag size="tiny" type="success" :bordered="false">已启用</NTag>
              </div>
              <div>
                系统会按各图源承受度自动以推荐安全极速运行（2 秒平滑慢启动 → RTT 膨胀提前避让 → HTTP 429 瞬降减半并冷却 → 403/验证码页秒级暂停，且同服务商多任务联动防叠加）。
              </div>
            </div>

            <NForm label-placement="left" label-width="132" size="small" :show-feedback="false">
              <NFormItem label="同时运行任务数">
                <NSpace align="center" :size="8">
                  <NInputNumber v-model:value="form.maxRunningTasks" :min="1" :max="16" style="width: 110px" />
                  <NButton
                    v-for="opt in [
                      { n: 1, label: '顺序排队 (1)' },
                      { n: 2, label: '2 并行' },
                      { n: 3, label: '默认并行 (3)' },
                    ]"
                    :key="opt.n"
                    size="tiny"
                    :type="form.maxRunningTasks === opt.n ? 'primary' : 'default'"
                    :secondary="form.maxRunningTasks !== opt.n"
                    @click="form.maxRunningTasks = opt.n"
                  >
                    {{ opt.label }}
                  </NButton>
                </NSpace>
              </NFormItem>
            </NForm>
          </div>
        </NCard>

        <!-- ③ 本地 HTTP 瓦片服务与拼接导出 -->
        <NCard size="small">
          <template #header>
            <span class="smk-card-head">
              <SmkIcon name="server" :size="15" style="color: var(--smk-accent)" />
              <span>本地 HTTP 瓦片服务与拼接导出</span>
            </span>
          </template>
          <NForm label-placement="left" label-width="132" size="small" :show-feedback="false" class="smk-form-stack">
            <NFormItem label="默认监听端口">
              <NSpace align="center" :size="8">
                <NInputNumber v-model:value="form.serverPort" :min="0" :max="65535" style="width: 130px" />
                <NText depth="3" style="font-size: 12px">0 表示自动分配可用端口（在「离线数据集」页一键启停）</NText>
              </NSpace>
            </NFormItem>
            <NFormItem label="允许局域网访问">
              <NSpace align="center" :size="8">
                <NSwitch v-model:value="form.serverLan" />
                <NText depth="3" style="font-size: 12px">
                  {{ form.serverLan ? '监听 0.0.0.0（同网段设备/QGIS 可只读访问离线瓦片）' : '仅本机 127.0.0.1 访问（推荐）' }}
                </NText>
              </NSpace>
            </NFormItem>
            <NFormItem label="随应用自动启动">
              <NSpace align="center" :size="8">
                <NSwitch v-model:value="form.serverAutoStart" />
                <NText depth="3" style="font-size: 12px">打开麻雀地图工具箱时自动启动本地瓦片服务</NText>
              </NSpace>
            </NFormItem>
            <NFormItem label="导出内存预算 (MB)">
              <NSpace align="center" :size="8">
                <NInputNumber
                  v-model:value="form.exportMemoryBudgetMb"
                  :min="64"
                  :max="8192"
                  :step="128"
                  style="width: 130px"
                />
                <NButton
                  v-for="mb in [512, 1024, 2048]"
                  :key="mb"
                  size="tiny"
                  :type="form.exportMemoryBudgetMb === mb ? 'primary' : 'default'"
                  :secondary="form.exportMemoryBudgetMb !== mb"
                  @click="form.exportMemoryBudgetMb = mb"
                >
                  {{ mb }} MB
                </NButton>
              </NSpace>
            </NFormItem>
          </NForm>
        </NCard>

        <!-- ④ 网络与代理 -->
        <NCard size="small">
          <template #header>
            <span class="smk-card-head">
              <SmkIcon name="compass" :size="15" style="color: var(--smk-accent)" />
              <span>网络与代理</span>
            </span>
          </template>
          <NForm label-placement="left" label-width="132" size="small" :show-feedback="false" class="smk-form-stack">
            <NFormItem label="代理模式">
              <NSpace align="center" :size="8">
                <NSelect
                  v-model:value="form.proxyMode"
                  style="width: 240px"
                  :options="[
                    { label: '跟随系统代理', value: 'system' },
                    { label: '不使用代理', value: 'none' },
                    { label: 'HTTP 代理', value: 'http' },
                    { label: 'SOCKS5 代理', value: 'socks5' },
                  ]"
                />
                <NButton size="small" secondary :loading="proxyTesting" @click="runProxyTest">
                  测试代理
                </NButton>
                <NText v-if="proxyResult" depth="2" style="font-size: 12px">{{ proxyResult }}</NText>
              </NSpace>
            </NFormItem>
            <NFormItem v-if="form.proxyMode === 'http' || form.proxyMode === 'socks5'" label="代理 URL">
              <NInput v-model:value="form.proxyUrl" placeholder="http://127.0.0.1:7890" />
            </NFormItem>
            <NFormItem label="User-Agent">
              <NInput v-model:value="form.userAgent" placeholder="留空使用内置默认 UA" />
            </NFormItem>
            <NFormItem label="超时阈值 (ms)">
              <div style="display: flex; align-items: center; gap: 16px; flex-wrap: wrap">
                <span style="display: inline-flex; align-items: center; gap: 8px">
                  <NText depth="3" style="font-size: 12px">连接</NText>
                  <NInputNumber v-model:value="form.connectTimeoutMs" :min="1000" :max="120000" :step="500" style="width: 140px" />
                </span>
                <span style="display: inline-flex; align-items: center; gap: 8px">
                  <NText depth="3" style="font-size: 12px">请求</NText>
                  <NInputNumber v-model:value="form.requestTimeoutMs" :min="1000" :max="120000" :step="1000" style="width: 140px" />
                </span>
              </div>
            </NFormItem>
          </NForm>
        </NCard>

        <!-- ④ 凭据与预览缓存 -->
        <NCard size="small">
          <template #header>
            <span class="smk-card-head">
              <SmkIcon name="key" :size="15" style="color: var(--smk-accent)" />
              <span>凭据与预览缓存</span>
            </span>
          </template>
          <div class="smk-form-stack">
            <div style="display: flex; flex-direction: column; gap: 6px">
              <div v-for="c in creds" :key="c.name" class="smk-cred-row">
                <NSpace align="center" :size="8">
                  <NText strong class="smk-mono">{{ c.name }}</NText>
                  <NText depth="3" style="font-size: 12px">{{ CRED_LABELS[c.name] ?? '' }}</NText>
                  <NTag size="tiny" :bordered="false" :type="c.isSet ? 'success' : 'default'">
                    {{ c.isSet ? '已设置' : '未设置' }}
                  </NTag>
                </NSpace>
                <NSpace :size="6">
                  <NButton size="tiny" type="primary" secondary @click="openCredModal(c.name)">
                    设置
                  </NButton>
                  <NButton v-if="c.isSet" size="tiny" quaternary type="error" @click="removeCred(c.name)">
                    删除
                  </NButton>
                </NSpace>
              </div>
              <NText v-if="creds.length === 0" depth="3" style="font-size: 12px">
                凭据状态需在桌面窗口中读取 Windows 凭据管理器。
              </NText>
            </div>

            <NForm label-placement="left" label-width="132" size="small" :show-feedback="false" class="smk-form-stack">
              <NFormItem label="在线预览缓存 (MB)">
                <NInputNumber v-model:value="form.previewCacheMb" :min="8" :max="2048" style="width: 180px" />
              </NFormItem>
              <NFormItem label="日志级别">
                <NSpace align="center">
                  <NSelect
                    v-model:value="form.logLevel"
                    style="width: 140px"
                    :options="[
                      { label: 'Debug', value: 'debug' },
                      { label: 'Info', value: 'info' },
                      { label: 'Warn', value: 'warn' },
                    ]"
                  />
                  <NButton v-if="logDir" size="tiny" secondary @click="openPath(logDir)">
                    打开日志目录
                  </NButton>
                </NSpace>
              </NFormItem>
            </NForm>
          </div>
        </NCard>
      </div>
    </div>

    <NModal v-model:show="credModalOpen" preset="dialog" :title="`配置凭据: ${credModalName}`">
      <NInput
        v-model:value="credModalSecret"
        type="password"
        show-password-on="click"
        placeholder="请输入 API Key / Token"
      />
      <template #action>
        <NButton @click="credModalOpen = false">取消</NButton>
        <NButton type="primary" @click="submitCred">保存</NButton>
      </template>
    </NModal>
  </div>
</template>

<style scoped>
.smk-settings-column {
  max-width: 780px;
  margin: 0 auto;
  padding-bottom: 24px;
}

.smk-settings-stack {
  display: flex;
  flex-direction: column;
  gap: 14px;
}

.smk-card-head {
  display: inline-flex;
  align-items: center;
  gap: 8px;
}

.smk-form-stack {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.smk-info-banner {
  padding: 10px 12px;
  border-radius: 8px;
  background: var(--smk-surface-2);
  border: 1px solid var(--smk-border);
  font-size: 12px;
  color: var(--smk-text-2);
  line-height: 1.55;
}

.smk-cred-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 7px 11px;
  background: var(--smk-surface-2);
  border: 1px solid var(--smk-border);
  border-radius: 8px;
}
</style>
