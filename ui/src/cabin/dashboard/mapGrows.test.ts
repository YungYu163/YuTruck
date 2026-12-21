import { describe, expect, it } from 'vitest'
import { mapGrows } from './mapGrows'

describe('mapGrows', () => {
  it('needs both road speed and a full idle period', () => {
    // Exactly on both thresholds already counts.
    expect(mapGrows(true, 30, 30_000)).toBe(true)
    expect(mapGrows(true, 85, 60_000)).toBe(true)
    // Crawling or stopped: the widgets stay.
    expect(mapGrows(true, 29, 60_000)).toBe(false)
    expect(mapGrows(true, 0, 600_000)).toBe(false)
    // Recently touched: not yet.
    expect(mapGrows(true, 80, 29_000)).toBe(false)
    // Speed in reverse is still driving.
    expect(mapGrows(true, -35, 30_000)).toBe(true)
  })

  it('stays shrunk while the feature is switched off', () => {
    expect(mapGrows(false, 90, 600_000)).toBe(false)
  })
})
