import { describe, expect, it } from 'vitest'
import { nextOverSpeed } from './speedState'

describe('overspeed hysteresis', () => {
  it('does not flicker at the boundary', () => {
    expect(nextOverSpeed(false, 80, 80)).toBe(false)
    expect(nextOverSpeed(false, 81, 80)).toBe(true)
    expect(nextOverSpeed(true, 80, 80)).toBe(true)
    expect(nextOverSpeed(true, 79, 80)).toBe(false)
    expect(nextOverSpeed(true, 90, 0)).toBe(false)
  })
})

describe('overspeed invalid telemetry', () => {
  it('never sticks red on NaN or infinity', () => {
    expect(nextOverSpeed(true, Number.NaN, 80)).toBe(false)
    expect(nextOverSpeed(true, 90, Number.NaN)).toBe(false)
    expect(nextOverSpeed(false, Number.POSITIVE_INFINITY, 80)).toBe(false)
  })
})
