import { type CustomWallpaper, fileUrl } from '../shared/customize'
import type { Appearance } from './state/appearance'

/**
 * 桌布登記表：內置桌布在此定義，玩家自備的經 `customWallpaper` 轉換加入。
 * 與圖示（icons.ts）一樣，介面只經此表引用桌布。
 *
 * 每張桌布有深、淺兩個版本：兩張圖，或同一張圖兼用（玩家自備圖）。
 * 缺其中一個時以另一個為準，介面外觀亦隨之（例如只有深色版便配深色玻璃）。
 */
export interface Wallpaper {
  id: string
  name: string
  variants: Partial<Record<Appearance, string>>
}

/**
 * 純色桌布：即場生成一張全屏尺寸的 SVG
 * （桌布圖須自報尺寸，見 `prepareWallpaper`）。
 */
function plain(colour: string): string {
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="1280" height="720"><rect width="1280" height="720" fill="${colour}"/></svg>`
  return `data:image/svg+xml,${encodeURIComponent(svg)}`
}

/**
 * 內置桌布：Silk（預設）與 Plain（無圖案，深淺各一純色）。
 * 玩家可在同伴程式的自訂頁加入自備桌布。
 */
export const BUILT_IN_WALLPAPERS: Wallpaper[] = [
  { id: 'silk', name: 'Silk', variants: { dark: '/wallpapers/silk.dark.jpg', light: '/wallpapers/silk.jpg' } },
  { id: 'plain', name: 'Plain', variants: { dark: plain('#0b0b0d'), light: plain('#eceef2') } },
]

export const DEFAULT_WALLPAPER_ID = BUILT_IN_WALLPAPERS[0].id

/**
 * 在 `wallpapers` 中找 `id` 所指的桌布；找不到（例如已被玩家移除）
 * 便退回預設桌布，再找不到便用第一張內置桌布。
 */
export function findWallpaper(id: string, wallpapers: Wallpaper[]): Wallpaper {
  for (const wanted of [id, DEFAULT_WALLPAPER_ID]) {
    const found = wallpapers.find((wallpaper) => wallpaper.id === wanted)
    if (found) return found
  }
  return BUILT_IN_WALLPAPERS[0]
}

/** 把玩家自備桌布轉成登記表格式，檔案位址以 `base` 為根。 */
export function customWallpaper(wallpaper: CustomWallpaper, base: string): Wallpaper {
  const variants: Wallpaper['variants'] = {
    ...(wallpaper.dark ? { dark: fileUrl(base, wallpaper.dark) } : {}),
    ...(wallpaper.light ? { light: fileUrl(base, wallpaper.light) } : {}),
  }
  return { id: wallpaper.id, name: wallpaper.name, variants }
}

/**
 * 為 `appearance` 挑選要顯示的版本，並回報介面須配合使用的外觀：
 * 有該外觀的版本便用它，否則用另一外觀的版本、外觀亦隨之切換。
 */
export function pickVariant(
  wallpaper: Wallpaper,
  appearance: Appearance,
): { appearance: Appearance; src: string } {
  const order: Appearance[] = appearance === 'dark' ? ['dark', 'light'] : ['light', 'dark']
  for (const candidate of order) {
    const src = wallpaper.variants[candidate]
    if (src) return { appearance: candidate, src }
  }
  throw new Error(`wallpaper ${wallpaper.id} has no variants`)
}

/** `wallpapers` 中任何一張可能顯示的全部圖檔（供預先準備）。 */
export function allWallpaperSources(wallpapers: Wallpaper[]): string[] {
  const sources: string[] = []
  for (const wallpaper of wallpapers) {
    sources.push(...Object.values(wallpaper.variants))
  }
  return sources
}

/**
 * 把桌布一次繪成恰好 `width` × `height` 的點陣圖（覆蓋式裁切、高品質縮小），
 * 回傳其 object URL。畫面只顯示這些預備好的點陣圖：原圖若巨大或帶大量濾鏡，
 * 交叉淡化（連同其上的玻璃模糊）逐格縮放或重繪會令動畫頓挫。
 */
export async function prepareWallpaper(src: string, width: number, height: number): Promise<string> {
  const image = new Image()
  image.src = src
  await image.decode()

  // 沒有 width/height 屬性的 SVG 只會自報一個很小的預設尺寸（例如 267×150），
  // 照此繪製再拉大便會模糊；桌布 SVG 必須自報尺寸，在此提醒。
  if (src.endsWith('.svg') && image.naturalWidth < width / 2) {
    console.warn(`wallpaper ${src} has no intrinsic size; add width/height to its <svg> element`)
  }

  // 覆蓋式裁切：取原圖中央與目標同比例的一塊，縮放至目標尺寸。
  const scale = Math.max(width / image.naturalWidth, height / image.naturalHeight)
  const cropWidth = width / scale
  const cropHeight = height / scale
  const cropX = (image.naturalWidth - cropWidth) / 2
  const cropY = (image.naturalHeight - cropHeight) / 2

  const canvas = document.createElement('canvas')
  canvas.width = width
  canvas.height = height
  const context = canvas.getContext('2d')
  if (!context) return src
  context.imageSmoothingEnabled = true
  context.imageSmoothingQuality = 'high'
  context.drawImage(image, cropX, cropY, cropWidth, cropHeight, 0, 0, width, height)

  const blob = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, 'image/png'))
  return blob ? URL.createObjectURL(blob) : src
}
