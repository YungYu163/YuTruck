import { describe, expect, it, vi } from 'vitest'

// The app's line isn't there in a test (bridge.ts reads the page's address as it loads).
vi.mock('../setup', () => ({ gameRunning: vi.fn() }))
import { clampProgress, glideCeiling } from './room'

describe('gliding map progress guards', () => {
  it('clamps builder progress to a sane fraction', () => {
    expect(clampProgress(null)).toBeNull()
    expect(clampProgress(Number.NaN)).toBeNull()
    expect(clampProgress(Number.POSITIVE_INFINITY)).toBeNull()
    expect(clampProgress(-0.5)).toBe(0)
    expect(clampProgress(1.5)).toBe(1)
    expect(clampProgress(0.42)).toBe(0.42)
  })

  it('never settles behind the builder word', () => {
    // A stage whose end the word has already passed (stage/word mismatch) must not drag it back.
    expect(glideCeiling(0.5, 0.03)).toBe(0.5)
    expect(glideCeiling(0.5, 0.881)).toBeCloseTo(0.53)
    expect(glideCeiling(0.99, 1)).toBeCloseTo(0.9994)
  })
})
