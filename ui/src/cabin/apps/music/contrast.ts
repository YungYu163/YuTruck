import { type RefObject, useEffect, useState } from 'react'

/**
 * 玻璃欄底下夠光時，欄上文字要轉深色才讀得清（蘋果的玻璃正是
 * 這樣平滑切換）。判斷方法：直接看欄底下實際壓着的東西——
 * 圖片（封面、編輯精選圖）讀它在欄下那部分的像素；以純色繪製
 * 的東西（預覽封面）讀它的 --cover 顏色；兩者都不是便當作頁面
 * 底色。蘋果的圖片伺服器容許跨來源讀像素（有回應 CORS），
 * 所以封面像素讀得到。
 *
 * 本檔同時負責全屏正在播放頁的文字深淺：封面平均色經遮罩後
 * 還讀不讀得清，決定用哪一套文字色。
 */

/** 駕駛室的兩套外觀：light 是深色文字，dark 是白色文字。 */
export type Look = 'light' | 'dark'

type Rgb = [number, number, number]

/** 文字背後實際看到的底：封面佔多少（經遮罩後的濃度），
 *  其餘部分由甚麼顏色補上（遮罩與玻璃本身）。 */
export interface Backdrop {
  cover: number
  rest: Rgb
}

// ---------------------------------------------------------------------------
// 顏色與亮度
// ---------------------------------------------------------------------------

/** 把一個 sRGB 通道（0–255）換算成線性光強，依 WCAG 的定義。 */
function linearChannel(value: number): number {
  const ratio = value / 255
  return ratio <= 0.04045 ? ratio / 12.92 : Math.pow((ratio + 0.055) / 1.055, 2.4)
}

/** 三個通道合成相對亮度：0 是黑，1 是白。綠色權重最高，
 *  因為人眼對綠最敏感。 */
function rgbLuminance(red: number, green: number, blue: number): number {
  return 0.2126 * linearChannel(red) + 0.7152 * linearChannel(green) + 0.0722 * linearChannel(blue)
}

/**
 * 解析一個顏色字串的相對亮度。只認這裏會遇到的寫法：
 * #rgb、#rrggbb 與 rgb(…)／rgba(…)；認不出回傳 null。
 */
export function luminance(color: string): number | null {
  const value = color.trim()
  let channels: number[] | null = null

  const hex = /^#([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(value)
  if (hex) {
    const body = hex[1]
    const parts = body.length === 3 ? [body[0] + body[0], body[1] + body[1], body[2] + body[2]] : body.match(/../g)!
    channels = parts.map((part) => parseInt(part, 16))
  } else {
    const rgb = /^rgba?\(\s*([\d.]+)[\s,]+([\d.]+)[\s,]+([\d.]+)/i.exec(value)
    if (rgb) channels = [Number(rgb[1]), Number(rgb[2]), Number(rgb[3])]
  }

  if (!channels || channels.some((channel) => Number.isNaN(channel))) return null
  return rgbLuminance(channels[0], channels[1], channels[2])
}

/**
 * 切換深淺的兩條界線：亮過 LIGHT 轉深色文字，跌穿 DARK 才轉回
 * 淺色。兩線拉開距離，底色在邊緣徘徊時不會閃爍。（白色文字壓在
 * 0.36 以上的底，對比便低過 WCAG 大字要求的 3:1。）
 */
export const LIGHT = 0.36
export const DARK = 0.24

/** 玻璃本身疊上的一層白（--glass，深色外觀下為 12%）。 */
const GLASS_SHARE = 0.12

/**
 * 一組採樣亮度合成「欄下整體有多光」：只取較光的一半平均，
 * 因為文字讀不讀得清取決於最光的位置；再算入玻璃那層白。
 * 沒有採樣時回傳 0。
 */
export function lightness(lights: number[]): number {
  if (lights.length === 0) return 0
  const brightestFirst = [...lights].sort((a, b) => b - a)
  const brighterHalf = brightestFirst.slice(0, Math.ceil(brightestFirst.length / 2))
  const average = brighterHalf.reduce((sum, each) => sum + each, 0) / brighterHalf.length
  return average * (1 - GLASS_SHARE) + GLASS_SHARE
}

/** 現在該不該用深色文字：要越過另一邊的界線才改變現狀。 */
export function goesLight(now: number, wasLight: boolean): boolean {
  return wasLight ? now > DARK : now > LIGHT
}

/** 兩個亮度之間的 WCAG 對比值。 */
function contrastRatio(a: number, b: number): number {
  const lighter = Math.max(a, b)
  const darker = Math.min(a, b)
  return (lighter + 0.05) / (darker + 0.05)
}

/** WCAG 對一般閱讀文字要求的最低對比。 */
const READABLE = 4.5

/**
 * 封面平均色為 cover、文字背後底層為 backdrop 時，該用哪一套
 * 文字。先用目前外觀（appearance）那套；讀得清就用它，讀不清
 * 而另一套明顯較好時才換（例如深色外觀遇上淺色封面，改用
 * 深色文字）。backdrop 按現況計算，不隨文字選擇改變。
 */
export function wordsOver(cover: Rgb, appearance: Look, backdrop: Backdrop): Look {
  const blended = cover.map((channel, index) => channel * backdrop.cover + backdrop.rest[index] * (1 - backdrop.cover))
  const under = rgbLuminance(blended[0], blended[1], blended[2])
  // 深色文字亮度近 0，白色文字近 1。
  const score = (look: Look): number => contrastRatio(look === 'light' ? 0 : 1, under)
  const alternative: Look = appearance === 'light' ? 'dark' : 'light'
  if (score(appearance) >= READABLE) return appearance
  return score(alternative) > score(appearance) ? alternative : appearance
}

/** 某套外觀的文字在封面上的 class（定義在 shell.css）：
 *  light 外觀用深字，dark 外觀用白字。 */
export function wordsClass(look: Look): string {
  return look === 'light' ? 'words-dark' : 'words-light'
}

// ---------------------------------------------------------------------------
// 圖片像素：縮到小圖再讀，平均與局部亮度都夠用
// ---------------------------------------------------------------------------

/** 縮圖邊長。只需大概顏色，24×24 已足夠，讀取又快。 */
const THUMB = 24

/** 已讀好的像素（或確定讀不到），按圖片地址存放。 */
const pixelCache = new Map<string, ImageData | 'unreadable'>()
/** 正在讀取中的圖片，避免同一張重複載入。 */
const pixelLoading = new Map<string, Promise<void>>()

/** 載入並縮小一張圖，讀好後放入快取；成功失敗都會 resolve。 */
function loadPixels(src: string): Promise<void> {
  const pending = pixelLoading.get(src)
  if (pending) return pending

  const task = new Promise<void>((done) => {
    const image = new Image()
    image.crossOrigin = 'anonymous'
    // 用 onload 而非 decode()：後者要等一幀繪製才完成，較慢。
    image.onload = () => {
      try {
        const canvas = document.createElement('canvas')
        canvas.width = THUMB
        canvas.height = THUMB
        const context = canvas.getContext('2d', { willReadFrequently: true })!
        context.drawImage(image, 0, 0, THUMB, THUMB)
        pixelCache.set(src, context.getImageData(0, 0, THUMB, THUMB))
      } catch {
        pixelCache.set(src, 'unreadable')
      }
      done()
    }
    image.onerror = () => {
      pixelCache.set(src, 'unreadable')
      done()
    }
    image.src = src
  })
  pixelLoading.set(src, task)
  return task
}

/** 同步取已快取的像素；未讀過便在背景開始讀，今次回傳 null。 */
function cachedPixels(src: string): ImageData | null {
  const known = pixelCache.get(src)
  if (known instanceof ImageData) return known
  if (!known) void loadPixels(src)
  return null
}

/** 一張圖的平均顏色（即它被重度模糊後呈現的色）；讀不到回傳 null。 */
async function averageColour(src: string): Promise<Rgb | null> {
  await loadPixels(src)
  const data = pixelCache.get(src)
  if (!(data instanceof ImageData)) return null
  const totals: Rgb = [0, 0, 0]
  for (let offset = 0; offset < data.data.length; offset += 4) {
    totals[0] += data.data[offset]
    totals[1] += data.data[offset + 1]
    totals[2] += data.data[offset + 2]
  }
  const pixelCount = data.data.length / 4
  return [totals[0] / pixelCount, totals[1] / pixelCount, totals[2] / pixelCount]
}

/**
 * 封面 src 之上該用哪一套文字（判定見 wordsOver，底層取目前
 * 外觀的那組 backdrop）。新封面像素未讀好前沿用上一張的結果，
 * 配合封面交叉淡出不跳色；沒有封面或讀不到時用外觀本身那套。
 */
export function useWordsOver(src: string | null, appearance: Look, backdrops: Record<Look, Backdrop>): Look {
  const [colour, setColour] = useState<Rgb | null>(null)

  useEffect(() => {
    if (!src) return
    let stillCurrent = true
    void averageColour(src).then((read) => {
      if (stillCurrent) setColour(read)
    })
    return () => {
      stillCurrent = false
    }
  }, [src])

  if (!src || !colour) return appearance
  return wordsOver(colour, appearance, backdrops[appearance])
}

/**
 * 圖片在頁面座標 x、y 處的亮度。圖片以 object-fit: cover 填滿
 * 它的框（等比放大、置中裁切），要先把座標換算回原圖位置，
 * 再對應到縮圖像素。像素未載入或讀不到時回傳 null。
 */
export function pictureAt(picture: HTMLImageElement, x: number, y: number): number | null {
  const data = cachedPixels(picture.currentSrc || picture.src)
  if (!data) return null

  const box = picture.getBoundingClientRect()
  const ratio = (picture.naturalWidth || 1) / (picture.naturalHeight || 1)
  // cover 的實際繪製尺寸：闊高各取「填滿框」與「按比例」較大者。
  const drawnWidth = Math.max(box.width, box.height * ratio)
  const drawnHeight = Math.max(box.height, box.width / ratio)
  const across = (x - box.left + (drawnWidth - box.width) / 2) / drawnWidth
  const down = (y - box.top + (drawnHeight - box.height) / 2) / drawnHeight

  const column = Math.min(THUMB - 1, Math.max(0, Math.floor(across * THUMB)))
  const row = Math.min(THUMB - 1, Math.max(0, Math.floor(down * THUMB)))
  const offset = (row * THUMB + column) * 4
  return rgbLuminance(data.data[offset], data.data[offset + 1], data.data[offset + 2])
}

// ---------------------------------------------------------------------------
// 玻璃欄底下是甚麼
// ---------------------------------------------------------------------------

/** 沒有圖片時以 --cover 純色代表自己的元素。 */
const COVERED = '.am-cover, .am-hero-art, .am-category, .am-artist-head'

/** 欄顯示期間多久重新看一次底下（捲動時亦會即時重看）。 */
const CHECK_EVERY_MS = 200

/** 立即看一次，之後定時與捲動時重看；回傳清理函式。 */
function watchUnderneath(check: () => void): () => void {
  check()
  const timer = setInterval(check, CHECK_EVERY_MS)
  document.addEventListener('scroll', check, { capture: true, passive: true })
  return () => {
    clearInterval(timer)
    document.removeEventListener('scroll', check, { capture: true })
  }
}

/** 頁面在 x、y 處（欄 bar 之下）的亮度；判斷不到便用頁面底色 page。 */
function brightnessAt(bar: HTMLElement, x: number, y: number, page: number): number {
  const underneath = document.elementsFromPoint(x, y).find((each) => !bar.contains(each) && !each.closest('.am-toast'))
  if (!underneath) return page

  const covered = underneath.closest<HTMLElement>(COVERED)
  const picture =
    underneath instanceof HTMLImageElement
      ? underneath
      : (covered?.querySelector<HTMLImageElement>(':scope > img') ?? null)
  if (picture) {
    const seen = pictureAt(picture, x, y)
    if (seen !== null) return seen
  }

  const declared = covered ? getComputedStyle(covered).getPropertyValue('--cover') : ''
  return luminance(declared) ?? page
}

/**
 * 欄底下是否夠光（文字應轉深色）。只在 shown 時監看；
 * 結論要連續兩次檢查一致才生效，避免捲動途中一閃而過的
 * 淺色區塊令文字跳來跳去。
 */
export function useBackdropLight(bar: RefObject<HTMLElement | null>, shown: boolean): boolean {
  const [light, setLight] = useState(false)

  useEffect(() => {
    if (!shown) return
    let showing = light
    let agreements = 0

    const check = () => {
      const element = bar.current
      if (!element) return
      const box = element.getBoundingClientRect()
      if (box.width === 0) return

      const page = luminance(getComputedStyle(element).getPropertyValue('--app-background')) ?? 0
      // 欄內兩行、每行七點採樣，避開邊緣。
      const samples: number[] = []
      for (const rowShare of [0.3, 0.7]) {
        for (let step = 1; step <= 7; step++) {
          samples.push(brightnessAt(element, box.left + (box.width * step) / 8, box.top + box.height * rowShare, page))
        }
      }

      const wanted = goesLight(lightness(samples), showing)
      agreements = wanted === showing ? 0 : agreements + 1
      if (agreements >= 2) {
        showing = wanted
        agreements = 0
        setLight(wanted)
      }
    }

    return watchUnderneath(check)
    // 只在顯示／隱藏時重新開始監看；目前深淺由 showing 延續。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [bar, shown])

  return light
}

/**
 * 欄是否壓在封面或圖片之上（藝人頁頭圖、精選大圖），而非一般
 * 頁面。壓在封面上時，所選分頁的主色可能與封面同色而消失，
 * 故要給它的透鏡加深色底（見 appleMusic.css）。只在 shown 時監看。
 */
export function useOverCover(bar: RefObject<HTMLElement | null>, shown: boolean): boolean {
  const [over, setOver] = useState(false)

  useEffect(() => {
    if (!shown) return

    const check = () => {
      const element = bar.current
      if (!element) return
      const box = element.getBoundingClientRect()
      if (box.width === 0) return

      let covered = false
      for (let step = 1; step <= 7 && !covered; step++) {
        const underneath = document
          .elementsFromPoint(box.left + (box.width * step) / 8, box.top + box.height / 2)
          // 跳過欄自己的元素、包着欄的容器（導航列、整個 app），
          // 以及浮在最上的提示。
          .find((each) => !element.contains(each) && !each.contains(element) && !each.closest('.am-toast'))
        covered = Boolean(underneath && (underneath instanceof HTMLImageElement || underneath.closest(COVERED)))
      }
      setOver(covered)
    }

    return watchUnderneath(check)
  }, [bar, shown])

  return over
}
