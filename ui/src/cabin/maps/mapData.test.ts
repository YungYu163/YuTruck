import { describe, expect, it } from 'vitest'
import { validManifest } from './mapData'

describe('map manifest validation', () => {
  it('accepts a complete manifest', () => {
    expect(validManifest({ minzoom: 4, maxzoom: 14, bounds: [-10, 35, 30, 70], centre: [10, 50] })).toBe(true)
  })
  it('rejects truncated or nonsensical manifests instead of crashing the map', () => {
    expect(validManifest(null)).toBe(false)
    expect(validManifest({ minzoom: 4 })).toBe(false)
    expect(validManifest({ minzoom: 14, maxzoom: 4, bounds: [-10, 35, 30, 70], centre: [10, 50] })).toBe(false)
    expect(validManifest({ minzoom: 4, maxzoom: 14, bounds: [-10, 35, Number.NaN, 70], centre: [10, 50] })).toBe(false)
  })
})

describe('map manifest optional fields', () => {
  const base = { minzoom: 4, maxzoom: 14, bounds: [-10, 35, 30, 70], centre: [10, 50] }
  it('rejects half-written optional fields instead of trusting them', () => {
    expect(validManifest({ ...base, labels: 'Bari' })).toBe(false)
    expect(validManifest({ ...base, scale: 0 })).toBe(false)
    expect(validManifest({ ...base, scale: Number.NaN })).toBe(false)
    expect(validManifest({ ...base, tiles: 42 })).toBe(false)
    expect(validManifest({ ...base, world: { file: 'world.json', bounds: [0, 0, 1] } })).toBe(false)
    expect(validManifest({ ...base, bounds: [30, 35, -10, 70] })).toBe(false)
    expect(validManifest({ ...base, centre: [999, 50] })).toBe(false)
  })
  it('still accepts a complete manifest with its optional fields', () => {
    expect(
      validManifest({
        ...base,
        labels: [],
        scale: 19,
        tiles: 'tiles-1',
        places: 'places.json',
        world: { file: 'world.json', bounds: [-10, 35, 30, 70], cut: [null, null, null, null] },
      }),
    ).toBe(true)
  })
})
