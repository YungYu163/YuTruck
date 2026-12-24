import { describe, expect, it } from 'vitest'
import {
  ETS2_COUNTRY_RULES,
  expectedLaneOffsetSign,
  inferDrivingSide,
  trafficRulesOf,
} from './trafficRules'

describe('European traffic rules', () => {
  it('only GB and IE drive on the left in ETS2', () => {
    const left = ETS2_COUNTRY_RULES.filter((r) => r.drivingSide === 'left').map((r) => r.code)
    expect(left).toEqual(['GB', 'IE'])
    expect(trafficRulesOf('SE')?.drivingSide).toBe('right')
    expect(trafficRulesOf('DE')?.drivingSide).toBe('right')
    expect(trafficRulesOf('XX')).toBeNull()
  })

  it('expected lane offset sign follows driving side', () => {
    expect(expectedLaneOffsetSign('right')).toBe(1)
    expect(expectedLaneOffsetSign('left')).toBe(-1)
  })

  it('infers driving side from offset majority, Malmö right-hand', () => {
    expect(inferDrivingSide([3.5, 4, 2, 5, 3, -3])).toBe('right')
    expect(inferDrivingSide([-3.5, -4, -2, -5, -3, 3])).toBe('left')
    expect(inferDrivingSide([3, -3])).toBeNull()
    expect(inferDrivingSide([null, undefined, 0])).toBeNull()
  })
})
