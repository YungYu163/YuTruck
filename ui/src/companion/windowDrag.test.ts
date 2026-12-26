import { describe, expect, it } from 'vitest'
import { shouldStartWindowDrag } from './windowDrag'

describe('YuTruck window dragging', () => {
  it('starts only from a primary-button press on the drag strip', () => {
    expect(shouldStartWindowDrag(0, null)).toBe(true)
    expect(shouldStartWindowDrag(1, null)).toBe(false)
    expect(shouldStartWindowDrag(2, null)).toBe(false)
  })
})
