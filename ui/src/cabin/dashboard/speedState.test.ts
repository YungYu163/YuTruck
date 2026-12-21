import { describe, expect, it } from 'vitest'
import { nextOverSpeed } from './speedState'

describe('nextOverSpeed', () => {
  it('holds its state across the limit instead of flickering', () => {
    expect(nextOverSpeed(false, 80, 80)).toBe(false)
    expect(nextOverSpeed(false, 81, 80)).toBe(true)
    // Still warning at the limit; clears a full unit below it.
    expect(nextOverSpeed(true, 80, 80)).toBe(true)
    expect(nextOverSpeed(true, 79, 80)).toBe(false)
    // No limit known: no warning.
    expect(nextOverSpeed(true, 90, 0)).toBe(false)
  })

  it('never warns on non-finite telemetry', () => {
    expect(nextOverSpeed(true, Number.NaN, 80)).toBe(false)
    expect(nextOverSpeed(true, 90, Number.NaN)).toBe(false)
    expect(nextOverSpeed(false, Number.POSITIVE_INFINITY, 80)).toBe(false)
  })
})
