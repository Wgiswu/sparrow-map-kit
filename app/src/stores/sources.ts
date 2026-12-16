import { computed, ref } from 'vue'
import { defineStore } from 'pinia'
import { isTauriRuntime } from '@/api/invoke'
import { listSources, setSourceEnabled, setSourceFavorite } from '@/api/sources'
import { notifyError } from '@/api/error'
import type { SourceInfo } from '@/api/types'

const PREVIEW_DEMO_SOURCES: SourceInfo[] = [
  {
    id: 'google-terrain',
    name: '谷歌 地形',
    group: '谷歌',
    kind: 'xyz',
    datum: 'GCJ02',
    tms: 'WebMercatorQuad',
    zoom: [0, 20],
    tileSize: 256,
    format: 'jpeg',
    attribution: '© Google Maps',
    notice: '仅供个人学习研究，禁止商用。国内访问通常需要代理。',
    limits: { concurrency: 48, qps: 0 },
    builtin: true,
    enabled: true,
    favorite: true,
    overridden: false,
    needsCredential: false,
    credentialName: null,
    hasCredential: false,
  },
  {
    id: 'google-satellite',
    name: '谷歌 影像',
    group: '谷歌',
    kind: 'xyz',
    datum: 'WGS84',
    tms: 'WebMercatorQuad',
    zoom: [0, 20],
    tileSize: 256,
    format: 'jpeg',
    attribution: '© Google Maps',
    notice: '仅供个人学习研究，禁止商用。国内访问通常需要代理。',
    limits: { concurrency: 48, qps: 0 },
    builtin: true,
    enabled: true,
    favorite: true,
    overridden: false,
    needsCredential: false,
    credentialName: null,
    hasCredential: false,
  },
  {
    id: 'google-label',
    name: '谷歌 路网注记（透明叠加）',
    group: '谷歌',
    kind: 'xyz',
    datum: 'GCJ02',
    tms: 'WebMercatorQuad',
    zoom: [0, 20],
    tileSize: 256,
    format: 'png',
    attribution: '© Google Maps',
    notice: '仅供个人学习研究，禁止商用。透明路网与地名叠加层。',
    limits: { concurrency: 48, qps: 0 },
    builtin: true,
    enabled: true,
    favorite: false,
    overridden: false,
    needsCredential: false,
    credentialName: null,
    hasCredential: false,
  },
  {
    id: 'esri-world-boundaries',
    name: 'Esri 全球边界注记（透明叠加）',
    group: 'Esri',
    kind: 'xyz',
    datum: 'WGS84',
    tms: 'WebMercatorQuad',
    zoom: [0, 19],
    tileSize: 256,
    format: 'png',
    attribution: 'Powered by Esri',
    notice: '纯 WGS84 透明边界与地名叠加层。',
    limits: { concurrency: 48, qps: 0 },
    builtin: true,
    enabled: true,
    favorite: false,
    overridden: false,
    needsCredential: false,
    credentialName: null,
    hasCredential: false,
  },
  {
    id: 'amap-satellite',
    name: '高德 卫星影像',
    group: '高德',
    kind: 'xyz',
    datum: 'GCJ02',
    tms: 'WebMercatorQuad',
    zoom: [1, 18],
    tileSize: 256,
    format: 'jpeg',
    attribution: '高德地图',
    notice: '仅供个人学习研究，禁止商用',
    limits: { concurrency: 16, qps: 60 },
    builtin: true,
    enabled: true,
    favorite: true,
    overridden: false,
    needsCredential: false,
    credentialName: null,
    hasCredential: false,
  },
  {
    id: 'amap-road',
    name: '高德 矢量图',
    group: '高德',
    kind: 'xyz',
    datum: 'GCJ02',
    tms: 'WebMercatorQuad',
    zoom: [1, 18],
    tileSize: 256,
    format: 'png',
    attribution: '高德地图',
    notice: '仅供个人学习研究，禁止商用',
    limits: { concurrency: 16, qps: 60 },
    builtin: true,
    enabled: true,
    favorite: true,
    overridden: false,
    needsCredential: false,
    credentialName: null,
    hasCredential: false,
  },
  {
    id: 'amap-label',
    name: '高德 路网注记（透明叠加）',
    group: '高德',
    kind: 'xyz',
    datum: 'GCJ02',
    tms: 'WebMercatorQuad',
    zoom: [1, 18],
    tileSize: 256,
    format: 'png',
    attribution: '高德地图',
    notice: '仅供个人学习研究，禁止商用',
    limits: { concurrency: 16, qps: 60 },
    builtin: true,
    enabled: true,
    favorite: false,
    overridden: false,
    needsCredential: false,
    credentialName: null,
    hasCredential: false,
  },
  {
    id: 'tianditu-img',
    name: '天地图影像底图',
    group: '天地图',
    kind: 'xyz',
    datum: 'CGCS2000',
    tms: 'WebMercatorQuad',
    zoom: [1, 18],
    tileSize: 256,
    format: 'jpeg',
    attribution: '国家地理信息公共服务平台',
    notice: '',
    limits: { concurrency: 8, qps: 30 },
    builtin: true,
    enabled: true,
    favorite: false,
    overridden: false,
    needsCredential: true,
    credentialName: 'tianditu_tk',
    hasCredential: false,
  },
  {
    id: 'tianditu-cia',
    name: '天地图影像注记（透明）',
    group: '天地图',
    kind: 'xyz',
    datum: 'CGCS2000',
    tms: 'WebMercatorQuad',
    zoom: [1, 18],
    tileSize: 256,
    format: 'png',
    attribution: '国家地理信息公共服务平台',
    notice: '',
    limits: { concurrency: 8, qps: 30 },
    builtin: true,
    enabled: true,
    favorite: false,
    overridden: false,
    needsCredential: true,
    credentialName: 'tianditu_tk',
    hasCredential: false,
  },
  {
    id: 'osm-standard',
    name: 'OpenStreetMap 标准',
    group: 'OpenStreetMap',
    kind: 'xyz',
    datum: 'WGS84',
    tms: 'WebMercatorQuad',
    zoom: [0, 19],
    tileSize: 256,
    format: 'png',
    attribution: '© OpenStreetMap contributors',
    notice: '',
    limits: { concurrency: 4, qps: 8 },
    builtin: true,
    enabled: true,
    favorite: true,
    overridden: false,
    needsCredential: false,
    credentialName: null,
    hasCredential: false,
  },
  {
    id: 'arcgis-imagery',
    name: 'ArcGIS World Imagery',
    group: 'ArcGIS',
    kind: 'xyz',
    datum: 'WGS84',
    tms: 'WebMercatorQuad',
    zoom: [0, 19],
    tileSize: 256,
    format: 'jpeg',
    attribution: 'Esri',
    notice: '',
    limits: { concurrency: 12, qps: 40 },
    builtin: true,
    enabled: true,
    favorite: false,
    overridden: false,
    needsCredential: false,
    credentialName: null,
    hasCredential: false,
  },
]

export const useSourcesStore = defineStore('sources', () => {
  const items = ref<SourceInfo[]>(isTauriRuntime() ? [] : PREVIEW_DEMO_SOURCES.map((s) => ({ ...s })))
  const loading = ref(false)

  const enabledSources = computed(() => items.value.filter((s) => s.enabled))

  function findById(id: string | null | undefined): SourceInfo | undefined {
    if (!id) return undefined
    return items.value.find((s) => s.id === id)
  }

  async function refresh(): Promise<void> {
    if (!isTauriRuntime()) return
    loading.value = true
    try {
      items.value = await listSources()
    } catch (e) {
      notifyError(e)
    } finally {
      loading.value = false
    }
  }

  async function toggleFavorite(id: string, favorite: boolean): Promise<void> {
    if (!isTauriRuntime()) {
      const target = items.value.find((s) => s.id === id)
      if (target) target.favorite = favorite
      return
    }
    try {
      await setSourceFavorite(id, favorite)
      await refresh()
    } catch (e) {
      notifyError(e)
    }
  }

  async function toggleEnabled(id: string, enabled: boolean): Promise<void> {
    if (!isTauriRuntime()) {
      const target = items.value.find((s) => s.id === id)
      if (target) target.enabled = enabled
      return
    }
    try {
      await setSourceEnabled(id, enabled)
      await refresh()
    } catch (e) {
      notifyError(e)
    }
  }

  return { items, loading, enabledSources, findById, refresh, toggleFavorite, toggleEnabled }
})
