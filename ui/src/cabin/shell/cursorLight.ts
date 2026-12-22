// 游標下方明暗的判斷，用來決定游標要轉深色還是維持淺色。
//
// 圖片以其像素本身判斷，影片與地圖畫布無法由頁面讀取、視為無從判斷，
// 其餘元素取第一個足夠不透明的背景色；全螢幕播放器一律當作深色。

import { goesLight, luminance, pictureAt } from '../apps/music/contrast'

/** 取出顏色字串尾端的透明度（0 至 1）；沒有寫明時回傳 null。 */
function alphaOf(color: string): number | null {
  const match = /^rgba?\([^)]*[,/]\s*([\d.]+)(%?)\s*\)$/i.exec(color.trim())
  if (!match) return null
  return Number(match[1]) / (match[2] ? 100 : 1)
}

/**
 * 顏色的亮度，前提是它足夠不透明、確實是看得見的那一層
 * （透明度須大於一半）；否則回傳 null。
 */
export function solidLuminance(color: string): number | null {
  const alpha = alphaOf(color)
  if (alpha !== null && !(alpha > 0.5)) return null
  if (color === 'transparent') return null
  return luminance(color)
}

/** 單一元素在指定座標提供的亮度線索；undefined 表示繼續往下找。 */
function clueFrom(element: Element, x: number, y: number): number | null | undefined {
  if (element.closest('.yt-player')) return 0
  if (element instanceof HTMLImageElement) return pictureAt(element, x, y)
  if (element instanceof HTMLVideoElement || element instanceof HTMLCanvasElement) return null
  const background = solidLuminance(getComputedStyle(element).backgroundColor)
  return background !== null ? background : undefined
}

/** 座標處頁面的明暗（0 深、1 淺）；無從判斷時回傳 null。 */
export function lightAt(x: number, y: number): number | null {
  for (const element of document.elementsFromPoint(x, y)) {
    const clue = clueFrom(element, x, y)
    if (clue !== undefined) return clue
  }
  return null
}

/** 判斷時取樣的相對位置：中心加上下左右，距離約為游標圓環的 reach。 */
const SAMPLE_OFFSETS: [number, number][] = [
  [0, 0],
  [-12, 0],
  [12, 0],
  [0, -12],
  [0, 12],
]

/**
 * 座標處是否應顯示深色游標：取周圍各點亮度的平均再交給門檻判斷，
 * `wasLight` 為先前狀態；周圍完全無從判斷時回傳 null（維持原狀）。
 */
export function lightUnder(x: number, y: number, wasLight: boolean): boolean | null {
  const readings = SAMPLE_OFFSETS.map(([dx, dy]) => lightAt(x + dx, y + dy)).filter(
    (reading): reading is number => reading !== null,
  )
  if (readings.length === 0) return null
  const average = readings.reduce((total, reading) => total + reading, 0) / readings.length
  return goesLight(average, wasLight)
}
