import type { EstimateResult, SourceInfo, TileOutputFormat, ZoomEstimate } from '@/api/types'
import { isTransparentOverlaySource } from './layers'

export interface DisplayZoomRow {
  z: number
  tiles: number
  bytes: number
  sampled: boolean
}

export interface DisplayEstimate {
  totalTiles: number
  estBytes: number
  estSecs: number
  isSampled: boolean
  estRateTilesPerSec: number
  rows: DisplayZoomRow[]
  warnings: string[]
}

type SourceVisualKind = 'imagery' | 'overlay' | 'vector'

function classifySource(source: SourceInfo | undefined): SourceVisualKind {
  if (!source) return 'imagery'
  if (isTransparentOverlaySource(source)) {
    return 'overlay'
  }
  const haystack = `${source.id} ${source.name} ${source.group}`.toLowerCase()
  if (
    source.format === 'jpeg' ||
    haystack.includes('satellite') ||
    haystack.includes('imagery') ||
    haystack.includes('img') ||
    haystack.includes('影像') ||
    haystack.includes('卫星')
  ) {
    return 'imagery'
  }
  return 'vector'
}

function jpegQualityScale(quality: number): number {
  const clamped = Math.max(50, Math.min(100, quality || 85))
  return 0.55 + ((clamped - 50) / 50) * 0.75
}

/**
 * 估算输出格式相对于上游原始瓦片字节数的倍率（用于实测抽样结果的转码体积修正）。
 */
export function transcodeSizeMultiplier(
  source: SourceInfo | undefined,
  outputFormat: TileOutputFormat,
  jpegQuality: number,
): number {
  if (outputFormat === 'original') return 1.0
  const kind = classifySource(source)
  const srcFmt = source?.format ?? 'auto'
  const qScale = jpegQualityScale(jpegQuality)

  if (outputFormat === 'png') {
    if (srcFmt === 'png') return 1.0
    if (kind === 'imagery' || srcFmt === 'jpeg') return 4.5
    return 1.15
  }
  if (outputFormat === 'jpeg') {
    if (srcFmt === 'jpeg') return qScale
    if (srcFmt === 'png') return 0.75 * qScale
    return 0.95 * qScale
  }
  // 无损 WebP
  if (srcFmt === 'webp') return 1.0
  if (kind === 'imagery' || srcFmt === 'jpeg') return 3.6
  return 0.85
}

/**
 * 未执行网络抽样时的经验单瓦片字节数（按图源类别与目标输出格式）。
 */
export function empiricalBytesPerTile(
  source: SourceInfo | undefined,
  outputFormat: TileOutputFormat,
  jpegQuality: number,
): number {
  const kind = classifySource(source)
  const qScale = jpegQualityScale(jpegQuality)

  if (kind === 'imagery') {
    switch (outputFormat) {
      case 'png':
        return 112_640 // ~110 KB（遥感影像无损 PNG）
      case 'jpeg':
        return Math.round(22_528 * qScale)
      case 'webp':
        return 87_040 // ~85 KB（遥感影像无损 WebP）
      default:
        return 22_528 // ~22 KB（原始 JPEG）
    }
  }

  if (kind === 'overlay') {
    switch (outputFormat) {
      case 'jpeg':
        return Math.round(9_216 * qScale)
      case 'webp':
        return 6_144
      default:
        return 7_168 // ~7 KB（透明标注层 PNG）
    }
  }

  // 矢量栅格化电子地图 / 地形图
  switch (outputFormat) {
    case 'jpeg':
      return Math.round(15_360 * qScale)
    case 'webp':
      return 14_336
    default:
      return 18_432 // ~18 KB
  }
}

/**
 * 估算经验下载速率（瓦片/秒），用于未抽样前的实时耗时预估。
 */
export function empiricalTilesPerSec(source: SourceInfo | undefined): number {
  const conc = Math.max(1, source?.limits.concurrency ?? 32)
  // 典型单瓦片往返 180ms + 15% 慢启动与落盘开销余量（48 并发约 ~226 瓦片/s）
  let rate = (conc * 1000) / 180 * 0.85
  const qps = source?.limits.qps ?? 0
  if (qps > 0) {
    rate = Math.min(rate, qps)
  }
  return Math.max(0.5, rate)
}

function neighborRowBytesPerTile(perZoom: ZoomEstimate[], idx: number): number | null {
  for (let dist = 1; dist < perZoom.length; dist += 1) {
    const prev = perZoom[idx - dist]
    if (prev && prev.avgBytes !== null && prev.emptyRatio !== null) {
      return prev.avgBytes * (1 - prev.emptyRatio)
    }
    const next = perZoom[idx + dist]
    if (next && next.avgBytes !== null && next.emptyRatio !== null) {
      return next.avgBytes * (1 - next.emptyRatio)
    }
  }
  return null
}

/**
 * 生成面向界面展示的完整瓦片体积与耗时估算：
 * - 已完成网络抽样时：以实测样本为准，并按目标输出格式自动修正转码体积；
 * - 未抽样时：立即给出基于图源类型、输出格式与并发限速的经验估算，绝不展示覆盖计算毫秒数。
 */
export function computeDisplayEstimate(
  estimate: EstimateResult,
  source: SourceInfo | undefined,
  outputFormat: TileOutputFormat,
  jpegQuality: number,
): DisplayEstimate {
  const totalTiles = estimate.totalTiles
  const hasRealSample =
    estimate.estBytes !== null && estimate.perZoom.some((row) => row.sampleOk > 0)

  if (totalTiles === 0) {
    return {
      totalTiles: 0,
      estBytes: 0,
      estSecs: 0,
      isSampled: hasRealSample,
      estRateTilesPerSec: empiricalTilesPerSec(source),
      rows: estimate.perZoom.map((row) => ({
        z: row.z,
        tiles: 0,
        bytes: 0,
        sampled: row.sampleOk > 0,
      })),
      warnings: estimate.warnings,
    }
  }

  if (hasRealSample && estimate.estBytes !== null) {
    const mult = transcodeSizeMultiplier(source, outputFormat, jpegQuality)
    const fallbackPerTile =
      estimate.estBytes > 0
        ? (estimate.estBytes / totalTiles) * mult
        : empiricalBytesPerTile(source, outputFormat, jpegQuality)

    let totalBytes = 0
    const rows: DisplayZoomRow[] = estimate.perZoom.map((row, idx) => {
      let effPerTile: number
      if (row.avgBytes !== null && row.emptyRatio !== null) {
        effPerTile = row.avgBytes * (1 - row.emptyRatio) * mult
      } else {
        const neighbor = neighborRowBytesPerTile(estimate.perZoom, idx)
        effPerTile = neighbor !== null ? neighbor * mult : fallbackPerTile
      }
      const bytes = Math.round(row.tiles * effPerTile)
      totalBytes += bytes
      return {
        z: row.z,
        tiles: row.tiles,
        bytes,
        sampled: row.sampleOk > 0,
      }
    })

    const fallbackRate = empiricalTilesPerSec(source)
    const estSecs =
      estimate.estSecs !== null && estimate.estSecs > 0
        ? estimate.estSecs
        : Math.max(1, Math.ceil(totalTiles / fallbackRate))
    const estRateTilesPerSec = estSecs > 0 ? totalTiles / estSecs : fallbackRate

    return {
      totalTiles,
      estBytes: totalBytes,
      estSecs,
      isSampled: true,
      estRateTilesPerSec,
      rows,
      warnings: estimate.warnings,
    }
  }

  // 未抽样：使用经验模型立即给出体积与耗时预估
  const perTileBytes = empiricalBytesPerTile(source, outputFormat, jpegQuality)
  const estRate = empiricalTilesPerSec(source)
  let totalBytes = 0
  const rows: DisplayZoomRow[] = estimate.perZoom.map((row) => {
    const bytes = Math.round(row.tiles * perTileBytes)
    totalBytes += bytes
    return {
      z: row.z,
      tiles: row.tiles,
      bytes,
      sampled: false,
    }
  })

  return {
    totalTiles,
    estBytes: totalBytes,
    estSecs: Math.max(1, Math.ceil(totalTiles / estRate)),
    isSampled: false,
    estRateTilesPerSec: estRate,
    rows,
    warnings: estimate.warnings,
  }
}
