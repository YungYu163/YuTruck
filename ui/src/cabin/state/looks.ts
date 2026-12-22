import { useEffect, useMemo } from 'react'
import { create } from 'zustand'
import { CABIN_FILES, type Customizations, fileUrl, type IconStyle, NO_CUSTOMIZATIONS } from '../../shared/customize'
import { type AppIconRole, appIcon } from '../../shared/icons'
import { BUILT_IN_WALLPAPERS, customWallpaper, type Wallpaper } from '../wallpapers'
import { animateAppearance } from './launch'

// 玩家自己的桌布與圖標包（伴隨視窗的自訂頁），以及選了哪套圖標：
// 來自主機（`customize`、`settings` 訊息），或在伴隨視窗的示範裏
// 來自伴隨視窗本身（demo.ts），其檔案在其自己的地址。

interface Looks {
  custom: Customizations
  iconSet: string | null
  iconStyle: IconStyle
  /** 檔案所在位置。 */
  base: string
}

export const useLooks = create<Looks>()(() => ({
  custom: NO_CUSTOMIZATIONS,
  iconSet: null,
  iconStyle: 'auto',
  base: CABIN_FILES,
}))

export function isIconStyle(style: unknown): style is IconStyle {
  return style === 'auto' || style === 'light' || style === 'dark'
}

const ROLES: AppIconRole[] = ['maps', 'music', 'spotify', 'podcasts', 'settings', 'reefer', 'youtube', 'youtubeMusic']

const LOOKS = ['light', 'dark'] as const

/** 一套圖標包（`null`：自家圖標）在深淺兩種外觀下會顯示的每個圖標檔案。 */
function iconFiles(state: Looks, set: string | null): string[] {
  const chosen = state.custom.iconSets.find((iconSet) => iconSet.name === set)
  const files: string[] = []
  for (const role of ROLES) {
    for (const look of LOOKS) {
      const path = chosen?.icons[role]?.[look]
      files.push(path ? fileUrl(state.base, path) : appIcon(role, look))
    }
  }
  return files
}

/**
 * 已載入並解碼的圖標，留著備用：外觀切換時它們即時出現、跟著交叉
 * 淡化走，而不是淡化之後才跳出來。
 */
const ready = new Map<string, Promise<void>>()

function prepareOne(file: string): Promise<void> {
  let made = ready.get(file)
  if (!made) {
    const image = new Image()
    image.src = file
    made = image.decode().catch(() => {})
    ready.set(file, made)
  }
  return made
}

function prepare(files: string[]): Promise<void> {
  return Promise.all(files.map(prepareOne)).then(() => {})
}

/** 給外殼用：把在顯示的圖標在深淺兩種外觀下都備好，令深淺交叉淡化帶得動它們。 */
export function usePreparedIcons(): void {
  const files = useLooks((state) => iconFiles(state, state.iconSet).join('\n'))
  useEffect(() => void prepare(files.split('\n')), [files])
}

/** 換圖標時等新圖標備好的上限；等不到就照樣顯示。 */
const READY_WAIT_MS = 800

/** 圖標已被設定過一次（頁面載入後的第一份設定）。 */
let settled = false
/** 最近一次要求換圖標的編號。 */
let latest = 0

/**
 * 換圖標包或圖標外觀，如畫面切換深淺色一樣：等新圖標備好後，
 * 整屏一次交叉淡化（launch.ts）。
 */
export function setIcons(change: Partial<Pick<Looks, 'iconSet' | 'iconStyle'>>): void {
  const now = useLooks.getState()
  const set = change.iconSet === undefined ? now.iconSet : change.iconSet
  const style = change.iconStyle ?? now.iconStyle
  const call = ++latest
  // 第一次，頁面剛載入：是甚麼就顯示甚麼，不淡化。
  if (!settled) {
    settled = true
    useLooks.setState({ iconSet: set, iconStyle: style })
    return
  }
  if (set === now.iconSet && style === now.iconStyle) return
  const wait = new Promise((resolve) => setTimeout(resolve, READY_WAIT_MS))
  void Promise.race([prepare(iconFiles(now, set)), wait]).then(() => {
    // 期間來了更新的要求：顯示那一個。
    if (call === latest) animateAppearance(() => useLooks.setState({ iconSet: set, iconStyle: style }))
  })
}

/** 所有可選的桌布：自家的先，然後玩家的。 */
export function useWallpapers(): Wallpaper[] {
  const custom = useLooks((state) => state.custom.wallpapers)
  const base = useLooks((state) => state.base)
  return useMemo(() => [...BUILT_IN_WALLPAPERS, ...custom.map((w) => customWallpaper(w, base))], [custom, base])
}
