import { describe, expect, it } from 'vitest'
import { formatBytes, formatCount, formatDuration, formatRate } from '../format'

describe('format utils', () => {
  it('formats bytes cleanly', () => {
    expect(formatBytes(0)).toBe('0 B')
    expect(formatBytes(512)).toBe('512 B')
    expect(formatBytes(1536)).toBe('1.50 KB')
    expect(formatBytes(10 * 1024 * 1024)).toBe('10.0 MB')
  })

  it('formats count with thousands separator', () => {
    expect(formatCount(1234567)).toBe('1,234,567')
  })

  it('formats duration and rate', () => {
    expect(formatDuration(null)).toBe('--')
    expect(formatDuration(45)).toBe('45s')
    expect(formatDuration(125)).toBe('2m 5s')
    expect(formatDuration(3661)).toBe('1h 1m 1s')
    expect(formatDuration(90_000)).toBe('1天 1h')
    expect(formatRate(2048)).toBe('2.00 KB/s')
  })
})
