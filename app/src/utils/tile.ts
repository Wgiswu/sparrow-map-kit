export const MAX_LAT = 85.051_128_779_806_59

export interface TileCoord {
  z: number
  x: number
  y: number
}

export function lnglatToTileFrac(lng: number, lat: number, z: number): [number, number] {
  const n = 2 ** z
  const clampedLng = Math.min(180, Math.max(-180, lng))
  const clampedLat = Math.min(MAX_LAT, Math.max(-MAX_LAT, lat))
  const fx = ((clampedLng + 180) / 360) * n
  const rad = (clampedLat * Math.PI) / 180
  const fy = ((1 - Math.log(Math.tan(rad) + 1 / Math.cos(rad)) / Math.PI) / 2) * n
  return [fx, fy]
}

export function tileOf(lng: number, lat: number, z: number): TileCoord {
  const [fx, fy] = lnglatToTileFrac(lng, lat, z)
  const maxIdx = Math.max(0, 2 ** z - 1)
  const x = Math.min(maxIdx, Math.max(0, Math.floor(fx)))
  const y = Math.min(maxIdx, Math.max(0, Math.floor(fy)))
  return { z, x, y }
}

export function quadkey(z: number, x: number, y: number): string {
  if (z === 0) return ''
  let out = ''
  for (let i = z; i >= 1; i -= 1) {
    const mask = 1 << (i - 1)
    let digit = 0
    if ((x & mask) !== 0) digit += 1
    if ((y & mask) !== 0) digit += 2
    out += String(digit)
  }
  return out
}
