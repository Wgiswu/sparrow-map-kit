import { describe, expect, it } from 'vitest'
import type { EstimateResult, SourceInfo } from '@/api/types'
import { computeDisplayEstimate } from '../estimate'

const GOOGLE_SAT: SourceInfo = {
  id: 'google-satellite',
  name: '谷歌 影像',
  group: 'Google',
  kind: 'xyz',
  datum: 'WGS84',
  tms: 'WebMercatorQuad',
  zoom: [0, 20],
  tileSize: 256,
  format: 'jpeg',
  attribution: '',
  notice: '',
  limits: { concurrency: 48, qps: 0 },
  builtin: true,
  enabled: true,
  favorite: true,
  overridden: false,
  needsCredential: false,
  credentialName: null,
  hasCredential: false,
}

const OSM_STD: SourceInfo = {
  ...GOOGLE_SAT,
  id: 'osm-standard',
  name: 'OpenStreetMap 标准图',
  group: 'OSM',
  format: 'png',
  limits: { concurrency: 2, qps: 2 },
}

describe('computeDisplayEstimate', () => {
  it('produces immediate empirical volume and ETA when unsampled (never coverMs)', () => {
    const raw: EstimateResult = {
      perZoom: [
        { z: 10, tiles: 1000, sampled: 0, sampleOk: 0, avgBytes: null, emptyRatio: null },
        { z: 11, tiles: 4000, sampled: 0, sampleOk: 0, avgBytes: null, emptyRatio: null },
      ],
      totalTiles: 5000,
      estBytes: null,
      estSecs: null,
      coverMs: 2,
      warnings: [],
    }

    const orig = computeDisplayEstimate(raw, GOOGLE_SAT, 'original', 85)
    const png = computeDisplayEstimate(raw, GOOGLE_SAT, 'png', 85)

    expect(orig.isSampled).toBe(false)
    expect(orig.estBytes).toBeGreaterThan(50_000_000)
    expect(orig.estSecs).toBeGreaterThanOrEqual(15)
    expect(png.estBytes).toBeGreaterThan(orig.estBytes * 4)
    expect(orig.rows[0]?.bytes).toBeGreaterThan(0)
    expect(orig.rows[1]?.bytes).toBeGreaterThan(orig.rows[0]!.bytes)

    const osm = computeDisplayEstimate(raw, OSM_STD, 'original', 85)
    expect(osm.estSecs).toBe(2500) // 5000 tiles / 2 QPS
  })

  it('uses sampled stats and scales transcode volume when format changes', () => {
    const sampled: EstimateResult = {
      perZoom: [
        { z: 10, tiles: 1000, sampled: 6, sampleOk: 6, avgBytes: 20_000, emptyRatio: 0.1 },
        { z: 11, tiles: 4000, sampled: 0, sampleOk: 0, avgBytes: null, emptyRatio: null },
      ],
      totalTiles: 5000,
      estBytes: 90_000_000,
      estSecs: 25,
      coverMs: 3,
      warnings: [],
    }

    const orig = computeDisplayEstimate(sampled, GOOGLE_SAT, 'original', 85)
    const png = computeDisplayEstimate(sampled, GOOGLE_SAT, 'png', 85)

    expect(orig.isSampled).toBe(true)
    expect(orig.estSecs).toBe(25)
    expect(orig.estBytes).toBe(90_000_000)
    expect(orig.rows[1]?.bytes).toBe(72_000_000) // interpolated from z10 neighbor
    expect(png.estBytes).toBe(Math.round(90_000_000 * 4.5))
  })
})
