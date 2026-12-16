import { describe, expect, it } from 'vitest'
import {
  CHINA_PROVINCES_FALLBACK,
  CHINA_REGION,
  GLOBAL_REGION,
  allFallbackRegions,
  buildBboxAreaSpec,
  buildGlobalAreaSpec,
  regionItemDatum,
} from '@/data/chinaRegions'

describe('chinaRegions offline catalog', () => {
  it('contains all 34 Chinese provincial divisions', () => {
    expect(CHINA_PROVINCES_FALLBACK).toHaveLength(34)
    expect(CHINA_PROVINCES_FALLBACK.some((p) => p.adcode === '110000' && p.name === '北京市')).toBe(
      true,
    )
    expect(CHINA_PROVINCES_FALLBACK.some((p) => p.adcode === '440000' && p.name === '广东省')).toBe(
      true,
    )
    expect(allFallbackRegions().length).toBeGreaterThan(50)
  })

  it('builds valid single-rectangle global area spec without prime meridian seam', () => {
    const global = buildGlobalAreaSpec()
    expect(global.datum).toBe('WGS84')
    expect(global.geometry.polygons).toHaveLength(1)
    const ring = global.geometry.polygons[0]?.[0]
    expect(ring).toHaveLength(7)
    expect(ring?.[0]).toEqual([-180, -85.0511])
    expect(ring?.[2]).toEqual([180, -85.0511])
    expect(ring?.[0]).toEqual(ring?.[6])
    expect(buildBboxAreaSpec(GLOBAL_REGION).geometry.polygons).toHaveLength(1)
  })

  it('builds closed 5-point GCJ02 bbox polygon for China and preserves WGS84 for global', () => {
    expect(regionItemDatum(GLOBAL_REGION)).toBe('WGS84')
    expect(regionItemDatum(CHINA_REGION)).toBe('GCJ02')
    const spec = buildBboxAreaSpec(CHINA_REGION, ' · 外包矩形')
    expect(spec.datum).toBe('GCJ02')
    expect(spec.label).toBe('中国全境 · 外包矩形')
    const ring = spec.geometry.polygons[0]?.[0]
    expect(ring).toHaveLength(5)
    expect(ring?.[0]).toEqual(ring?.[4])
  })
})
