import type { AppIconRole } from './icons'

/**
 * 玩家自備的桌布與圖示集（同伴程式的自訂頁），即主機列出的清單
 * （`westplay_host::customize`）。檔案路徑相對於自訂資料夾；
 * 駕駛室頁面經 `https://westplay.customize/` 讀取，同伴程式經自家位址讀取。
 */
export interface Customizations {
  wallpapers: CustomWallpaper[]
  iconSets: IconSet[]
}

export interface CustomWallpaper {
  /** `custom:` 加檔案名稱（成對檔案取 `.dark`／`.light` 之前的名稱）。 */
  id: string
  name: string
  dark: string | null
  light: string | null
}

export interface IconSet {
  name: string
  /**
   * 此圖示集提供的圖示，按角色分，淺色與深色畫面各一份
   * （只有一個檔案時兩者相同）；未提供的角色或外觀沿用內置圖示。
   */
  icons: Partial<Record<AppIconRole, { light: string | null; dark: string | null }>>
}

/** 圖示採用哪種外觀：跟隨畫面（`auto`），或固定一種。 */
export type IconStyle = 'auto' | 'light' | 'dark'

export const NO_CUSTOMIZATIONS: Customizations = { wallpapers: [], iconSets: [] }

/** 駕駛室頁面讀取玩家檔案的位址（主機把資料夾映射到此處）。 */
export const CABIN_FILES = 'https://westplay.customize/'

/** 同伴程式讀取玩家檔案的位址（`westplay-customize` 協定經 WebView2 的寫法）。 */
export const COMPANION_FILES = 'http://westplay-customize.localhost/'

/**
 * 檔案在 `base` 之下的完整位址：路徑逐段編碼，
 * 因為檔案名稱可含空格、括號以至任何文字。
 */
export function fileUrl(base: string, path: string): string {
  const encoded: string[] = []
  for (const segment of path.split('/')) {
    encoded.push(encodeURIComponent(segment))
  }
  return base + encoded.join('/')
}
