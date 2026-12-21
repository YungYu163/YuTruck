// 由歌曲封面取色，作為「正在播放」頁的背景色。
//
// 做法是把封面縮成一小塊後讀像素，算出加權平均色，再保留它的色相、
// 把明度壓深、飽和度收斂，令白色文字在上面讀得清楚。Google 的圖片
// 主機容許頁面讀取像素；讀不到的圖片便不給顏色，頁面用回自己的深色底。

import { useEffect, useState } from 'react'

/** 取樣時把封面縮到的邊長（像素）；夠代表整體顏色，又夠便宜。 */
const SAMPLE_EDGE = 16

/** 已算過的封面顏色，以圖片網址為鍵；null 代表讀不到或無色可用。 */
const remembered = new Map<string, string | null>()

interface Rgb {
  r: number
  g: number
  b: number
}

/**
 * 像素的加權平均色（0 至 1）。近乎透明的像素不計；顏色愈鮮明的像素
 * 權重愈高，免得灰色背景把封面的主色洗淡。完全沒有可用像素時回傳 null。
 */
function weightedAverage(data: Uint8ClampedArray): Rgb | null {
  let sumR = 0
  let sumG = 0
  let sumB = 0
  let totalWeight = 0
  for (let offset = 0; offset + 3 < data.length; offset += 4) {
    const alpha = data[offset + 3]
    if (alpha < 128) continue
    const r = data[offset]
    const g = data[offset + 1]
    const b = data[offset + 2]
    const spread = Math.max(r, g, b) - Math.min(r, g, b)
    const weight = 0.2 + spread / 255
    sumR += r * weight
    sumG += g * weight
    sumB += b * weight
    totalWeight += weight
  }
  if (totalWeight === 0) return null
  return { r: sumR / totalWeight / 255, g: sumG / totalWeight / 255, b: sumB / totalWeight / 255 }
}

/** 把平均色換成深而柔和的 hsl 字串：色相不變，明度與飽和度封頂。 */
function deepen({ r, g, b }: Rgb): string {
  const highest = Math.max(r, g, b)
  const lowest = Math.min(r, g, b)
  const chroma = highest - lowest
  const lightness = (highest + lowest) / 2

  let hue = 0
  if (chroma > 0) {
    if (highest === r) hue = ((g - b) / chroma) % 6
    else if (highest === g) hue = (b - r) / chroma + 2
    else hue = (r - g) / chroma + 4
    hue = (hue * 60 + 360) % 360
  }
  const saturation = chroma === 0 ? 0 : chroma / (1 - Math.abs(2 * lightness - 1))
  const deepLightness = Math.min(0.24, Math.max(0.13, lightness * 0.45))
  const mutedSaturation = Math.min(0.42, saturation * 0.7)
  return `hsl(${Math.round(hue)} ${Math.round(mutedSaturation * 100)}% ${Math.round(deepLightness * 100)}%)`
}

/** 由一塊像素資料算出背景色（hsl 字串）；沒有可用像素時回傳 null。 */
export function colorOf(data: Uint8ClampedArray): string | null {
  const average = weightedAverage(data)
  return average === null ? null : deepen(average)
}

/** 把已載入的圖片畫到小畫布上取樣；畫布或像素讀不到時回傳 null。 */
function sampleImage(image: HTMLImageElement): string | null {
  try {
    const canvas = document.createElement('canvas')
    canvas.width = SAMPLE_EDGE
    canvas.height = SAMPLE_EDGE
    const context = canvas.getContext('2d', { willReadFrequently: true })!
    context.drawImage(image, 0, 0, SAMPLE_EDGE, SAMPLE_EDGE)
    return colorOf(context.getImageData(0, 0, SAMPLE_EDGE, SAMPLE_EDGE).data)
  } catch {
    return null
  }
}

/**
 * 圖片網址對應的封面色：讀好之前（或讀不到）為 null。結果會記住，
 * 同一封面再出現時即時有色，不必重讀。
 */
export function useCoverColor(src: string | undefined): string | null {
  const [shown, setShown] = useState<{ src: string | undefined; color: string | null }>(() => ({
    src,
    color: src ? (remembered.get(src) ?? null) : null,
  }))

  useEffect(() => {
    if (!src || remembered.has(src)) return
    let stillWanted = true
    const image = new Image()
    image.crossOrigin = 'anonymous'
    image.onload = () => {
      const found = sampleImage(image)
      remembered.set(src, found)
      if (stillWanted) setShown({ src, color: found })
    }
    image.onerror = () => remembered.set(src, null)
    image.src = src
    return () => {
      stillWanted = false
    }
  }, [src])

  // src 已換但 effect 尚未跑時，先給新圖的已知顏色（或 null），
  // 不要把上一首歌的顏色留在畫面上。
  if (shown.src === src) return shown.color
  return src ? (remembered.get(src) ?? null) : null
}
