import gcoord, { type CRSTypes } from 'gcoord'
import type { AreaSpec, Datum, MultiPolygonDto } from '@/api/types'

export interface AreaItem {
  id: string
  label: string
  datum: Datum
  geometry: MultiPolygonDto
  bufferTiles: number
  visible: boolean
  selected: boolean
}

function toGcoordCrs(datum: Datum): CRSTypes {
  switch (datum) {
    case 'GCJ02':
      return gcoord.GCJ02
    case 'BD09':
      return gcoord.BD09
    case 'WGS84':
    case 'CGCS2000':
      return gcoord.WGS84
  }
}

export function normalizeDatum(datum: Datum): 'WGS84' | 'GCJ02' | 'BD09' {
  return datum === 'CGCS2000' ? 'WGS84' : datum
}

export function convertPoint(pt: [number, number], from: Datum, to: Datum): [number, number] {
  if (normalizeDatum(from) === normalizeDatum(to)) {
    return [pt[0], pt[1]]
  }
  const out = gcoord.transform([pt[0], pt[1]], toGcoordCrs(from), toGcoordCrs(to))
  return [out[0] ?? pt[0], out[1] ?? pt[1]]
}

export function convertBbox(
  bbox: [number, number, number, number],
  from: Datum,
  to: Datum,
): [number, number, number, number] {
  const [w, s, e, n] = bbox
  if (e - w >= 350 || normalizeDatum(from) === normalizeDatum(to)) {
    return [w, s, e, n]
  }
  const corners: [number, number][] = [
    [w, s],
    [e, s],
    [e, n],
    [w, n],
  ]
  let minX = Infinity
  let minY = Infinity
  let maxX = -Infinity
  let maxY = -Infinity
  for (const pt of corners) {
    const [cx, cy] = convertPoint(pt, from, to)
    if (cx < minX) minX = cx
    if (cy < minY) minY = cy
    if (cx > maxX) maxX = cx
    if (cy > maxY) maxY = cy
  }
  return [
    Math.max(-180, Math.min(180, minX)),
    Math.max(-MAX_MERCATOR_LAT, Math.min(MAX_MERCATOR_LAT, minY)),
    Math.max(-180, Math.min(180, maxX)),
    Math.max(-MAX_MERCATOR_LAT, Math.min(MAX_MERCATOR_LAT, maxY)),
  ]
}

/**
 * 为 MapLibre 离线瓦片源计算安全的 `bounds`：
 * 下载产物写入的 `bounds` 为 WGS84，而 GCJ02/BD09 瓦片实际落在偏移后的瓦片格网上；
 * 取原范围与偏移后范围的并集，可避免高缩放级别下边缘 300–500m 瓦片被 MapLibre 提前裁剪。
 */
export function expandBoundsForDatum(
  bounds: [number, number, number, number] | null | undefined,
  datum: Datum | null | undefined,
): [number, number, number, number] | undefined {
  if (!bounds) return undefined
  if (!datum || normalizeDatum(datum) === 'WGS84' || bounds[2] - bounds[0] >= 350) {
    return bounds
  }
  const shifted = convertBbox(bounds, 'WGS84', datum)
  return [
    Math.min(bounds[0], shifted[0]),
    Math.min(bounds[1], shifted[1]),
    Math.max(bounds[2], shifted[2]),
    Math.max(bounds[3], shifted[3]),
  ]
}

export function convertMultiPolygon(
  geometry: MultiPolygonDto,
  from: Datum,
  to: Datum,
): MultiPolygonDto {
  if (normalizeDatum(from) === normalizeDatum(to)) {
    return geometry
  }
  return {
    polygons: geometry.polygons.map((rings) =>
      rings.map((ring) => ring.map((pt) => convertPoint(pt, from, to))),
    ),
  }
}

export function countVertices(geometry: MultiPolygonDto): number {
  let count = 0
  for (const poly of geometry.polygons) {
    for (const ring of poly) {
      count += ring.length
    }
  }
  return count
}

export function mergeAreasToSpec(areas: AreaItem[], targetDatum: Datum): AreaSpec {
  const polygons: [number, number][][][] = []
  const labels: string[] = []
  let maxBuffer = 0

  for (const a of areas) {
    const converted = convertMultiPolygon(a.geometry, a.datum, targetDatum)
    polygons.push(...converted.polygons)
    if (a.label.trim()) labels.push(a.label.trim())
    if (a.bufferTiles > maxBuffer) maxBuffer = a.bufferTiles
  }

  return {
    geometry: { polygons },
    datum: targetDatum,
    bufferTiles: Math.min(8, Math.max(0, maxBuffer)),
    label: labels.length > 0 ? labels.join('+') : null,
  }
}

export function areaToGeoJsonFeatures(
  area: AreaItem,
  displayDatum: Datum,
): GeoJSON.Feature<GeoJSON.Polygon>[] {
  const converted = convertMultiPolygon(area.geometry, area.datum, displayDatum)
  return converted.polygons.map((rings, idx) => ({
    type: 'Feature',
    properties: {
      id: `${area.id}-${idx}`,
      areaId: area.id,
      label: area.label,
    },
    geometry: {
      type: 'Polygon',
      coordinates: rings,
    },
  }))
}

export function computeAreaBbox(geometry: MultiPolygonDto): [number, number, number, number] | null {
  let minX = Infinity
  let minY = Infinity
  let maxX = -Infinity
  let maxY = -Infinity
  let any = false
  for (const poly of geometry.polygons) {
    for (const ring of poly) {
      for (const [x, y] of ring) {
        any = true
        if (x < minX) minX = x
        if (y < minY) minY = y
        if (x > maxX) maxX = x
        if (y > maxY) maxY = y
      }
    }
  }
  return any ? [minX, minY, maxX, maxY] : null
}

export const MAX_MERCATOR_LAT = 85.0511

export interface Bbox0360Input {
  startLng: number
  endLng: number
  startLat: number
  endLat: number
}

export interface Bbox0360Result {
  geometry: MultiPolygonDto
  focusBbox: [number, number, number, number]
}

/**
 * 将 0°–360° 经度范围与 [-85.0511°, 85.0511°] 纬度范围转换为合法的 [-180, 180] 多边形集合。
 * 约定：0°–180° 对应 0°–180°（东经），180°–360° 对应 -180°–0°（西经）。
 * 要求严格满足 0 <= startLng < endLng <= 360 且 -85.0511 <= startLat < endLat <= 85.0511。
 */
export function buildBbox0360Geometry(input: Bbox0360Input): Bbox0360Result {
  const { startLng, endLng, startLat, endLat } = input
  if (
    !Number.isFinite(startLng) ||
    !Number.isFinite(endLng) ||
    !Number.isFinite(startLat) ||
    !Number.isFinite(endLat)
  ) {
    throw new Error('请输入有效的经纬度数值')
  }
  if (startLng < 0 || startLng > 360 || endLng < 0 || endLng > 360) {
    throw new Error('经度范围必须在 0° – 360° 之间')
  }
  if (endLng <= startLng) {
    throw new Error('截止经度必须大于开始经度')
  }
  if (
    startLat < -MAX_MERCATOR_LAT ||
    startLat > MAX_MERCATOR_LAT ||
    endLat < -MAX_MERCATOR_LAT ||
    endLat > MAX_MERCATOR_LAT
  ) {
    throw new Error(`纬度范围必须在 -${MAX_MERCATOR_LAT}° – ${MAX_MERCATOR_LAT}° 之间`)
  }
  if (endLat <= startLat) {
    throw new Error('截止纬度必须大于开始纬度')
  }

  const rect = (w: number, e: number): [number, number][][] => [
    [
      [w, startLat],
      [e, startLat],
      [e, endLat],
      [w, endLat],
      [w, startLat],
    ],
  ]

  if (startLng === 0 && endLng === 360) {
    return {
      geometry: {
        polygons: [
          [
            [
              [-180, startLat],
              [0, startLat],
              [180, startLat],
              [180, endLat],
              [0, endLat],
              [-180, endLat],
              [-180, startLat],
            ],
          ],
        ],
      },
      focusBbox: [-180, startLat, 180, endLat],
    }
  }

  if (endLng <= 180) {
    return {
      geometry: { polygons: [rect(startLng, endLng)] },
      focusBbox: [startLng, startLat, endLng, endLat],
    }
  }

  if (startLng >= 180) {
    const w = startLng - 360
    const e = endLng - 360
    return {
      geometry: { polygons: [rect(w, e)] },
      focusBbox: [w, startLat, e, endLat],
    }
  }

  const westEnd = endLng - 360
  return {
    geometry: {
      polygons: [rect(startLng, 180), rect(-180, westEnd)],
    },
    focusBbox: [-180, startLat, 180, endLat],
  }
}
