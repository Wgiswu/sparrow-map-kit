import { describe, expect, it } from 'vitest'
import type { SourceInfo } from '@/api/types'
import { hasDatumMismatch, isTransparentOverlaySource } from '../layers'

function makeSource(partial: Partial<SourceInfo> & Pick<SourceInfo, 'id' | 'name'>): SourceInfo {
  return {
    group: '测试',
    kind: 'xyz',
    datum: 'WGS84',
    tms: 'WebMercatorQuad',
    zoom: [0, 18],
    tileSize: 256,
    format: 'png',
    attribution: '',
    notice: '',
    limits: { concurrency: 32, qps: 0 },
    builtin: true,
    enabled: true,
    favorite: false,
    overridden: false,
    needsCredential: false,
    credentialName: null,
    hasCredential: false,
    ...partial,
  }
}

describe('layers classification and datum alignment', () => {
  it('distinguishes transparent overlay sources from opaque vector/hybrid base maps', () => {
    expect(isTransparentOverlaySource(makeSource({ id: 'amap-label', name: '高德 路网注记（透明叠加）', datum: 'GCJ02' }))).toBe(true)
    expect(isTransparentOverlaySource(makeSource({ id: 'google-label', name: '谷歌 路网注记（透明叠加）', datum: 'GCJ02' }))).toBe(true)
    expect(isTransparentOverlaySource(makeSource({ id: 'esri-world-boundaries', name: 'Esri 全球边界注记（透明叠加）', datum: 'WGS84' }))).toBe(true)
    expect(isTransparentOverlaySource(makeSource({ id: 'tianditu-cia', name: '天地图 影像注记', datum: 'CGCS2000' }))).toBe(true)

    // Opaque base maps MUST NOT be misclassified as transparent overlays
    expect(isTransparentOverlaySource(makeSource({ id: 'amap-road', name: '高德 矢量图', datum: 'GCJ02' }))).toBe(false)
    expect(isTransparentOverlaySource(makeSource({ id: 'amap-road-nolabel', name: '高德 矢量图（无注记）', datum: 'GCJ02' }))).toBe(false)
    expect(isTransparentOverlaySource(makeSource({ id: 'google-road', name: '谷歌 矢量图', datum: 'GCJ02' }))).toBe(false)
    expect(isTransparentOverlaySource(makeSource({ id: 'google-hybrid', name: '谷歌 影像 + 注记', datum: 'GCJ02', format: 'jpeg' }))).toBe(false)
    expect(isTransparentOverlaySource(makeSource({ id: 'tencent-road', name: '腾讯 矢量图', datum: 'GCJ02' }))).toBe(false)
    expect(isTransparentOverlaySource(makeSource({ id: 'bing-cn-road', name: '必应（中国）矢量图', datum: 'GCJ02' }))).toBe(false)
    expect(isTransparentOverlaySource(makeSource({ id: 'tianditu-vec', name: '天地图 矢量图', datum: 'CGCS2000' }))).toBe(false)
  })

  it('detects WGS84 vs GCJ02 mismatch while treating CGCS2000 as WGS84-aligned', () => {
    expect(hasDatumMismatch('WGS84', 'WGS84')).toBe(false)
    expect(hasDatumMismatch('WGS84', 'CGCS2000')).toBe(false)
    expect(hasDatumMismatch('WGS84', 'GCJ02')).toBe(true)
    expect(hasDatumMismatch('GCJ02', 'GCJ02')).toBe(false)
    expect(hasDatumMismatch(undefined, 'GCJ02')).toBe(false)
  })
})
