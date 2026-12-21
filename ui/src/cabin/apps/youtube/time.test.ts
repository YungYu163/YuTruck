import { describe, expect, it } from 'vitest'
import { formatClock } from './time'

describe('formatClock 時鐘格式', () => {
  it('依 YouTube 慣例寫出分秒與時分秒', () => {
    expect(formatClock(0)).toBe('0:00')
    expect(formatClock(41.9)).toBe('0:41')
    expect(formatClock(814)).toBe('13:34')
    expect(formatClock(3730)).toBe('1:02:10')
  })

  it('負數與非有限值當作零', () => {
    expect(formatClock(-5)).toBe('0:00')
    expect(formatClock(Number.NaN)).toBe('0:00')
    expect(formatClock(Infinity)).toBe('0:00')
  })
})
