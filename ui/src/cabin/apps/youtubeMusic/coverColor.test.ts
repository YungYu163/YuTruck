import { describe, expect, it } from 'vitest'
import { colorOf } from './coverColor'

/** 把一串不透明的 RGB 三元組砌成像素資料。 */
function opaquePixels(...colors: [number, number, number][]): Uint8ClampedArray {
  return new Uint8ClampedArray(colors.flatMap(([r, g, b]) => [r, g, b, 255]))
}

function hueOf(color: string | null): number {
  const match = /hsl\((\d+)/.exec(color ?? '')
  if (!match) throw new Error(`預期 hsl 顏色，收到：${color}`)
  return Number(match[1])
}

describe('colorOf（封面取色）', () => {
  it('保留封面的色相，但壓深至適合作背景的明度', () => {
    const color = colorOf(opaquePixels([230, 120, 110], [240, 130, 120]))
    // 偏紅的封面色相應落在紅色附近，明度在深色背景的範圍內。
    expect(hueOf(color)).toBeLessThan(20)
    expect(color).toMatch(/^hsl\(\d+ \d+% (1[3-9]|2[0-4])%\)$/)
  })

  it('鮮明的像素比灰色像素更有話語權', () => {
    // 兩塊灰加一塊藍：若只作普通平均，色相會被灰拉走；加權後仍應偏藍。
    const hue = hueOf(colorOf(opaquePixels([128, 128, 128], [128, 128, 128], [40, 60, 220])))
    expect(hue).toBeGreaterThan(200)
    expect(hue).toBeLessThan(260)
  })

  it('純灰色封面給出無飽和度的深灰', () => {
    expect(colorOf(opaquePixels([128, 128, 128]))).toBe('hsl(0 0% 23%)')
  })

  it('沒有可用像素時不給顏色', () => {
    expect(colorOf(new Uint8ClampedArray([0, 0, 0, 0]))).toBeNull()
    expect(colorOf(new Uint8ClampedArray([]))).toBeNull()
  })

  it('近乎透明的像素不參與取色', () => {
    const pixels = new Uint8ClampedArray([255, 0, 0, 40, 40, 60, 220, 255])
    const hue = hueOf(colorOf(pixels))
    expect(hue).toBeGreaterThan(200)
    expect(hue).toBeLessThan(260)
  })
})
