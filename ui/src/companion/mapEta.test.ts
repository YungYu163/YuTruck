import { describe, expect, it } from 'vitest'
import { estimateSecondsLeft, etaLabel } from './mapEta'

describe('map ETA', () => {
  it('waits for enough movement before estimating', () => {
    expect(
      estimateSecondsLeft([
        { at: 0, progress: 0.1 },
        { at: 5000, progress: 0.2 },
      ]),
    ).toBeNull()
    expect(
      estimateSecondsLeft([
        { at: 0, progress: 0.1 },
        { at: 20000, progress: 0.105 },
      ]),
    ).toBeNull()
  })

  it('estimates from the recent rate', () => {
    expect(
      estimateSecondsLeft([
        { at: 0, progress: 0.2 },
        { at: 20000, progress: 0.4 },
      ]),
    ).toBe(60)
    expect(etaLabel(60)).toBe('~60 s')
    expect(etaLabel(181)).toBe('~4 min')
  })

  it('ignores samples before a restart', () => {
    expect(
      estimateSecondsLeft([
        { at: 0, progress: 0.8 },
        { at: 20000, progress: 0.1 },
        { at: 40000, progress: 0.3 },
      ]),
    ).toBe(70)
  })
})

describe('map ETA honesty', () => {
  it('stops promising an ETA once progress has stalled', () => {
    const samples = [
      { at: 0, progress: 0.2 },
      { at: 20_000, progress: 0.4 },
    ]
    expect(estimateSecondsLeft(samples, 25_000)).toBe(60)
    expect(estimateSecondsLeft(samples, 60_000)).toBeNull()
  })

  it('never labels nonsense seconds', () => {
    expect(etaLabel(Number.NaN)).toBeNull()
    expect(etaLabel(Number.POSITIVE_INFINITY)).toBeNull()
    expect(etaLabel(-30)).toBeNull()
  })
})
