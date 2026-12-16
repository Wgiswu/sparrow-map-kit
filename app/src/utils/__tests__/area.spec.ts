import { describe, expect, it } from 'vitest'
import {
  areaToGeoJsonFeatures,
  buildBbox0360Geometry,
  convertBbox,
  convertMultiPolygon,
  expandBoundsForDatum,
  mergeAreasToSpec,
} from '../area'

describe('area utils', () => {
  it('converts datum and merges areas to target datum', () => {
    const geom = {
      polygons: [
        [
          [
            [116.397, 39.909] as [number, number],
            [116.45, 39.909] as [number, number],
            [116.45, 39.95] as [number, number],
            [116.397, 39.95] as [number, number],
            [116.397, 39.909] as [number, number],
          ],
        ],
      ],
    }

    const gcj = convertMultiPolygon(geom, 'WGS84', 'GCJ02')
    const pt = gcj.polygons[0]?.[0]?.[0]
    expect(pt).toBeDefined()
    expect(pt![0]).not.toBeCloseTo(116.397, 4)

    const merged = mergeAreasToSpec(
      [
        {
          id: 'a1',
          label: '区1',
          datum: 'WGS84',
          geometry: geom,
          bufferTiles: 1,
          visible: true,
          selected: true,
        },
        {
          id: 'a2',
          label: '区2',
          datum: 'GCJ02',
          geometry: gcj,
          bufferTiles: 2,
          visible: true,
          selected: true,
        },
      ],
      'GCJ02',
    )
    expect(merged.datum).toBe('GCJ02')
    expect(merged.bufferTiles).toBe(2)
    expect(merged.label).toBe('区1+区2')
    expect(merged.geometry.polygons).toHaveLength(2)
  })

  it('converts 0-360 longitude ranges cleanly to valid WGS84 polygons', () => {
    const east = buildBbox0360Geometry({
      startLng: 116.25,
      endLng: 116.55,
      startLat: 39.82,
      endLat: 40.02,
    })
    expect(east.geometry.polygons).toHaveLength(1)
    expect(east.focusBbox).toEqual([116.25, 39.82, 116.55, 40.02])

    const west = buildBbox0360Geometry({
      startLng: 235,
      endLng: 295,
      startLat: 25,
      endLat: 50,
    })
    expect(west.geometry.polygons).toHaveLength(1)
    expect(west.focusBbox).toEqual([-125, 25, -65, 50])

    const pacific = buildBbox0360Geometry({
      startLng: 120,
      endLng: 240,
      startLat: -20,
      endLat: 20,
    })
    expect(pacific.geometry.polygons).toHaveLength(2)
    expect(pacific.geometry.polygons[0]?.[0]?.[0]).toEqual([120, -20])
    expect(pacific.geometry.polygons[0]?.[0]?.[1]).toEqual([180, -20])
    expect(pacific.geometry.polygons[1]?.[0]?.[0]).toEqual([-180, -20])
    expect(pacific.geometry.polygons[1]?.[0]?.[1]).toEqual([-120, -20])

    const globalBand = buildBbox0360Geometry({
      startLng: 0,
      endLng: 360,
      startLat: -85.0511,
      endLat: 85.0511,
    })
    expect(globalBand.geometry.polygons).toHaveLength(1)
    expect(globalBand.geometry.polygons[0]?.[0]).toHaveLength(7)

    expect(() =>
      buildBbox0360Geometry({
        startLng: 120,
        endLng: 120,
        startLat: 30,
        endLat: 40,
      }),
    ).toThrow('截止经度必须大于开始经度')

    expect(() =>
      buildBbox0360Geometry({
        startLng: 100,
        endLng: 120,
        startLat: 40,
        endLat: 30,
      }),
    ).toThrow('截止纬度必须大于开始纬度')
  })

  it('aligns GCJ02 administrative boundaries cleanly to both GCJ02 and WGS84 basemaps', () => {
    // 东城区前门箭楼 DataV 原生 GCJ-02 顶点
    const qianmenGcj: [number, number] = [116.397602, 39.898674]
    const area = {
      id: 'region-110101',
      label: '东城区',
      datum: 'GCJ02' as const,
      geometry: {
        polygons: [
          [
            [
              qianmenGcj,
              [116.418757, 39.898674] as [number, number],
              [116.418757, 39.917544] as [number, number],
              [116.397602, 39.917544] as [number, number],
              qianmenGcj,
            ],
          ],
        ],
      },
      bufferTiles: 0,
      visible: true,
      selected: true,
    }

    // 在 GCJ02 底图上零转换、不产生二次偏移
    const onGcj = areaToGeoJsonFeatures(area, 'GCJ02')
    expect(onGcj[0]?.geometry.coordinates[0]?.[0]).toEqual(qianmenGcj)

    // 在 WGS84 / CGCS2000 底图上准确反算回真实 WGS84 坐标 (~116.3914, 39.8973)
    const onWgs = areaToGeoJsonFeatures(area, 'WGS84')
    const ptWgs = onWgs[0]?.geometry.coordinates[0]?.[0]
    expect(ptWgs).toBeDefined()
    expect(ptWgs![0]).toBeCloseTo(116.3914, 3)
    expect(ptWgs![1]).toBeCloseTo(39.8973, 3)

    // BBOX 转换与离线 GCJ02 数据集边界扩展
    const gcjBbox: [number, number, number, number] = [116.3976, 39.8987, 116.4188, 39.9175]
    const wgsBbox = convertBbox(gcjBbox, 'GCJ02', 'WGS84')
    expect(wgsBbox[0]).toBeLessThan(gcjBbox[0] - 0.005)
    expect(convertBbox([-180, -85, 180, 85], 'WGS84', 'GCJ02')).toEqual([-180, -85, 180, 85])

    const expanded = expandBoundsForDatum(wgsBbox, 'GCJ02')
    expect(expanded).toBeDefined()
    expect(expanded![0]).toBeLessThanOrEqual(wgsBbox[0])
    expect(expanded![2]).toBeGreaterThanOrEqual(gcjBbox[2] - 1e-4)
  })
})
