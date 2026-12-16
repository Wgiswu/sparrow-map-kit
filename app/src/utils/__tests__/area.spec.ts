import { describe, expect, it } from 'vitest'
import { buildBbox0360Geometry, convertMultiPolygon, mergeAreasToSpec } from '../area'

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
})
