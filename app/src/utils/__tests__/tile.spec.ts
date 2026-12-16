import { describe, expect, it } from 'vitest'
import { lnglatToTileFrac, MAX_LAT, quadkey, tileOf } from '../tile'

describe('tile math utils', () => {
  it('matches Rust M1-T01 vectors', () => {
    const [fx, fy] = lnglatToTileFrac(0, 0, 1)
    expect(fx).toBeCloseTo(1, 10)
    expect(fy).toBeCloseTo(1, 10)

    const [fx0, fy0] = lnglatToTileFrac(-180, MAX_LAT, 10)
    expect(fx0).toBeCloseTo(0, 9)
    expect(fy0).toBeCloseTo(0, 9)

    expect(quadkey(3, 3, 5)).toBe('213')
    expect(tileOf(116.397, 39.909, 10)).toEqual({ z: 10, x: 843, y: 388 })
  })
})
