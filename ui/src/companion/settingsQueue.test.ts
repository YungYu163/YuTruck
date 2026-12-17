import { describe, expect, it } from 'vitest'
import { SerialQueue } from './settingsQueue'

describe('settings save queue', () => {
  it('runs saves in order even when the first is slow', async () => {
    const queue = new SerialQueue()
    const order: string[] = []
    const slow = queue.run(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20))
      order.push('slow')
    })
    const fast = queue.run(async () => {
      order.push('fast')
    })
    await Promise.all([slow, fast])
    expect(order).toEqual(['slow', 'fast'])
  })

  it('keeps going after a failed save', async () => {
    const queue = new SerialQueue()
    await expect(queue.run(async () => Promise.reject(new Error('no')))).rejects.toThrow('no')
    await expect(queue.run(async () => 42)).resolves.toBe(42)
  })
})
