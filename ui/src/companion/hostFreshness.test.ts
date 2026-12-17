import { describe, expect, it } from 'vitest'
import { hostFreshness } from './hostFreshness'

describe('host status freshness', () => {
  it('allows startup time, then calls silence stale', () => {
    expect(hostFreshness(null, 14_999)).toBe('never')
    expect(hostFreshness(null, 15_001)).toBe('stale')
    expect(hostFreshness(9_999, 60_000)).toBe('fresh')
    expect(hostFreshness(10_001, 60_000)).toBe('stale')
    expect(hostFreshness(500, 60_000)).toBe('fresh')
  })
})
