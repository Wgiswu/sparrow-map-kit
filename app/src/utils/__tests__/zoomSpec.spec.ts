import { describe, expect, it } from 'vitest'
import { parseZoomSpec } from '../zoomSpec'

describe('parseZoomSpec', () => {
  it('parses ranges and comma-separated values', () => {
    expect(parseZoomSpec('10-12,15,11')).toEqual([10, 11, 12, 15])
    expect(parseZoomSpec('8, 10, 12')).toEqual([8, 10, 12])
  })

  it('rejects invalid inputs', () => {
    expect(() => parseZoomSpec('')).toThrow()
    expect(() => parseZoomSpec('15-10')).toThrow()
    expect(() => parseZoomSpec('0-25')).toThrow()
  })
})
