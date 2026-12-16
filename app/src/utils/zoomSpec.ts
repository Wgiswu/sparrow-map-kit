export function parseZoomSpec(spec: string): number[] {
  const trimmed = spec.trim()
  if (!trimmed) {
    throw new Error('缩放级别规格不能为空')
  }
  const set = new Set<number>()
  for (const rawPart of trimmed.split(',')) {
    const part = rawPart.trim()
    if (!part) throw new Error(`无效缩放级别片段: ${spec}`)
    if (part.includes('-')) {
      const [aStr, bStr, extra] = part.split('-')
      if (extra !== undefined || !aStr || !bStr) {
        throw new Error(`无效缩放范围: ${part}`)
      }
      const a = Number(aStr.trim())
      const b = Number(bStr.trim())
      if (!Number.isInteger(a) || !Number.isInteger(b) || a < 0 || b > 24 || a > b) {
        throw new Error(`缩放级别范围非法: ${part}`)
      }
      for (let z = a; z <= b; z += 1) {
        set.add(z)
      }
    } else {
      const z = Number(part)
      if (!Number.isInteger(z) || z < 0 || z > 24) {
        throw new Error(`缩放级别非法: ${part}`)
      }
      set.add(z)
    }
  }
  return Array.from(set).sort((a, b) => a - b)
}
