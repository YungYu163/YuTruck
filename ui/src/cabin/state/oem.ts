import { pageRows, type ScreenLayoutId } from './screen'

// 貨車品牌自己的畫面邊條，留在車機四周（玻璃風格）。
// 我們從不繪製它：把邊條位置留成透明，遊戲原廠畫面自然透出來，
// 所以看到的是貨車真身的那條（Shell.tsx）。

export type OemStripId = 'daf-2021' | 'scania-2025'

/** 邊條佔去畫面左邊與底邊多少（以 1280x720 畫布計）。 */
export interface OemStripInsets {
  left: number
  bottom: number
}

export interface OemStrip {
  name: string
  insets: OemStripInsets
}

/** 邊距取自各佈局原廠地圖在遊戲 GPS 腳本裏的位置；車機坐進地圖的位置。 */
export const OEM_STRIPS: Record<OemStripId, OemStrip> = {
  // ui/dashboard/daf_2021_gps.sii（1280x720）：地圖由底起 106 至 656；
  // 上方的狀態列亦由車機覆蓋。
  'daf-2021': { name: 'DAF 2021', insets: { left: 0, bottom: 106 } },
  // ui/dashboard/scania_2025_gps.sii（1440x810）：地圖由左 108、由底 90 開始，
  // 換算到我們的畫布即 96 與 80。
  'scania-2025': { name: 'Scania Smart Dash', insets: { left: 96, bottom: 80 } },
}

export const NO_INSETS: OemStripInsets = { left: 0, bottom: 0 }

/**
 * 車機範圍伸入邊條多少（畫布像素）。遊戲把畫面畫進 1024x512 目標，
 * 邊緣會被濾開約 1.4 個畫布像素；剛好停在邊條界線會留一條半透明線，
 * 透出底下原廠地圖。伸入 2px，讓柔邊落在邊條自己的深色邊框上。
 */
export const STRIP_OVERLAP = 2

/**
 * 邊條邊距換成某佈局畫面上的頁面像素：先扣去伸入量，高度再按該畫面
 * 的頁面排版換算（`pageRows`；畫布行數原樣落在畫面上）；闊度即畫布的。
 */
export function frameInsets(insets: OemStripInsets, layout: ScreenLayoutId | null): OemStripInsets {
  const reach = (inset: number) => Math.max(0, inset - STRIP_OVERLAP)
  return { left: reach(insets.left), bottom: pageRows(reach(insets.bottom), layout) }
}

/** `auto` 保留貨車邊條；`off` 把整個畫面給車機。 */
export type OemMode = 'auto' | 'off'

/** `profileStrip` 是目前畫面設定檔的邊條（貨車沒有我們認識的邊條時為 `null`）。 */
export function resolveOemStrip(mode: OemMode, profileStrip: OemStripId | null): OemStripId | null {
  return mode === 'off' ? null : profileStrip
}
