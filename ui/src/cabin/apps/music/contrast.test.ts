import { describe, expect, it } from 'vitest'
import { DARK, goesLight, LIGHT, lightness, luminance, wordsOver } from './contrast'

describe('玻璃欄壓在淺色內容之上', () => {
  it('認得常見顏色寫法，認不出回傳 null', () => {
    expect(luminance('#000000')).toBe(0)
    expect(luminance('#fff')).toBeCloseTo(1)
    expect(luminance('rgb(11 11 13)')).toBeLessThan(0.01)
    expect(luminance('rgb(255, 255, 255)')).toBeCloseTo(1)
    expect(luminance('not a colour')).toBeNull()
  })

  it('淺色封面佔欄下過半便轉深字，深色頁面與深色封面不轉', () => {
    const peach = luminance('#f4c7a8')!
    const page = luminance('#0b0b0d')!
    expect(goesLight(lightness([peach, peach, peach, peach, page, page, page]), false)).toBe(true)
    expect(goesLight(lightness([page, page, page, page, page, page, page]), false)).toBe(false)
    const red = luminance('#8a1c22')!
    expect(goesLight(lightness([red, red, red, red, red, red, red]), false)).toBe(false)
    expect(lightness([])).toBe(0)
  })

  it('兩條界線之間保持現狀，不會來回閃爍', () => {
    const between = (LIGHT + DARK) / 2
    expect(goesLight(between, false)).toBe(false)
    expect(goesLight(between, true)).toBe(true)
    expect(goesLight(LIGHT + 0.01, false)).toBe(true)
    expect(goesLight(DARK - 0.01, true)).toBe(false)
  })
})

describe('wordsOver', () => {
  // 全屏正在播放頁的兩種底層：深色外觀是封面壓 42% 黑遮罩，
  // 淺色外觀是封面混入白色。
  const veiled = { cover: 0.58, rest: [0, 0, 0] as [number, number, number] }
  const whitened = { cover: 0.55, rest: [255, 255, 255] as [number, number, number] }

  it('深色外觀遇上淺色封面，改用深色文字', () => {
    expect(wordsOver([235, 240, 245], 'dark', veiled)).toBe('light')
    expect(wordsOver([200, 220, 240], 'dark', veiled)).toBe('light')
  })

  it('目前外觀的文字讀得清時不換', () => {
    expect(wordsOver([40, 30, 60], 'dark', veiled)).toBe('dark')
    expect(wordsOver([128, 128, 128], 'dark', veiled)).toBe('dark')
    expect(wordsOver([30, 30, 30], 'light', whitened)).toBe('light')
  })
})
