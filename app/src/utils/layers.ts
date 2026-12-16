import type { Datum, SourceInfo } from '@/api/types'

/**
 * 规范化坐标基准，用于判断底图与叠加层是否对齐。
 * CGCS2000 与 WGS84 在在线瓦片尺度下偏差小于 0.1m，可视为对齐。
 */
export function normalizeAlignmentDatum(datum: Datum): 'WGS84' | 'GCJ02' | 'BD09' {
  return datum === 'CGCS2000' ? 'WGS84' : datum
}

/**
 * 判断底图与叠加层之间是否存在明显的坐标系偏移（如 WGS84 vs GCJ02）。
 */
export function hasDatumMismatch(baseDatum: Datum | undefined, overlayDatum: Datum): boolean {
  if (!baseDatum) return false
  return normalizeAlignmentDatum(baseDatum) !== normalizeAlignmentDatum(overlayDatum)
}

/**
 * 精准识别真正的「透明叠加层」（路网注记 / 行政边界 / 地名标注）。
 * 排除不透明底图（如高德矢量图、谷歌矢量图、谷歌混合影像、腾讯矢量图、无注记矢量图等）。
 */
export function isTransparentOverlaySource(src: SourceInfo): boolean {
  // JPEG 格式不支持透明通道，必然是不透明底图（如 google-hybrid）
  if (src.format === 'jpeg') return false
  const id = src.id.toLowerCase()
  const name = src.name
  if (
    id.endsWith('-road') ||
    id.includes('nolabel') ||
    id.includes('hybrid') ||
    name.includes('矢量图') ||
    name.includes('电子地图')
  ) {
    return false
  }

  if (
    id.endsWith('-label') ||
    id.includes('boundaries') ||
    id.endsWith('-cia') ||
    id.endsWith('-cva') ||
    id.endsWith('-cta') ||
    id.endsWith('-ibo')
  ) {
    return true
  }

  return (
    name.includes('叠加') ||
    name.includes('透明') ||
    name.includes('标注') ||
    name.includes('路网') ||
    (name.includes('注记') && !name.includes('无注记') && !name.includes('+'))
  )
}
