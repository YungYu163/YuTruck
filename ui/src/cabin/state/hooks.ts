import { useEffect, useMemo } from 'react'
import { create } from 'zustand'
import { fileUrl } from '../../shared/customize'
import { type AppIconRole, appIcon } from '../../shared/icons'
import { findWallpaper, pickVariant } from '../wallpapers'
import { type Appearance, resolveAppearance } from './appearance'
import { animateAppearance } from './launch'
import { useLooks, useWallpapers } from './looks'
import { type OemStripId, resolveOemStrip } from './oem'
import { type ScreenProfile, screenProfile } from './screen'
import { useCabin, useLive } from './store'
import { cabClock } from '../../shared/host'
import type { ClockStyle } from '../../shared/format'
import { useText } from './text'

// 給元件用的讀取鈎子：把 store 裏的原始狀態，整理成畫面直接能用的形狀。

/**
 * 時鐘怎樣讀，按設定 › 日期與時間：12 小時制帶上午／下午（`timeOfDay`），
 * 側欄的則不帶，如手機狀態列。
 */
export function useClockStyle(timeOfDay = true): ClockStyle {
  const hours24 = useCabin((state) => state.hours24)
  const text = useText()
  return useMemo(() => ({ hours24, period: timeOfDay ? text.timeOfDay : null }), [hours24, timeOfDay, text])
}

export interface ResolvedLook {
  /** 介面實際用的外觀（跟隨實際顯示的桌布變體）。 */
  appearance: Appearance
  wallpaperSrc: string
}

/** 畫面上現在的外觀，跟隨想要的外觀（`useLookChanges`）；外殼起來之前為 `null`。 */
const useShownLook = create<{ look: ResolvedLook | null }>()(() => ({ look: null }))

/** 由外觀模式、貨車（時間、車頭燈）與桌布，算出想要的外觀與桌布圖。 */
function useWantedLook(): ResolvedLook {
  const mode = useCabin((state) => state.appearanceMode)
  const wallpaperId = useCabin((state) => state.wallpaperId)
  const wallpapers = useWallpapers()
  // 只選基本值：遙測每秒來約二十次，但這兩項每遊戲分鐘才變一次。
  const gameTime = useLive((state) => (state.telemetry ? cabClock(state.telemetry, state.clockShift) : null))
  const lowBeam = useLive((state) => state.telemetry?.lowBeam ?? false)

  return useMemo(() => {
    const wanted = resolveAppearance(mode, { gameTime, lowBeam })
    const { appearance, src } = pickVariant(findWallpaper(wallpaperId, wallpapers), wanted)
    return { appearance, wallpaperSrc: src }
  }, [mode, wallpaperId, wallpapers, gameTime, lowBeam])
}

/** 畫面上的外觀與桌布圖：所有東西都按這一份畫，令它整體一起變。 */
export function useLook(): ResolvedLook {
  const wanted = useWantedLook()
  return useShownLook((state) => state.look) ?? wanted
}

/**
 * 只給外殼用：把畫面帶到想要的外觀。外觀變了就整屏交叉淡化
 * （state/launch.ts）；同一外觀下換桌布，桌布自己淡入（Wallpaper.tsx）。
 */
export function useLookChanges(): void {
  const wanted = useWantedLook()
  useEffect(() => {
    const shown = useShownLook.getState().look
    if (shown?.appearance === wanted.appearance && shown.wallpaperSrc === wanted.wallpaperSrc) return
    const show = () => useShownLook.setState({ look: wanted })
    if (shown && shown.appearance !== wanted.appearance) animateAppearance(show)
    else show()
  }, [wanted])
}

/**
 * 應用的圖標，按圖標風格要求的外觀（`auto`：畫面自己的）：
 * 選了的圖標包的圖，包裏沒有那種外觀的就用自家的。
 */
export function useAppIcon(role: AppIconRole): string {
  const { appearance } = useLook()
  const look = useLooks((state) => (state.iconStyle === 'auto' ? appearance : state.iconStyle))
  const own = useLooks((state) => {
    const path = state.custom.iconSets.find((set) => set.name === state.iconSet)?.icons[role]?.[look]
    return path ? fileUrl(state.base, path) : null
  })
  return own ?? appIcon(role, look)
}

/** 車機怎樣貼合遊戲畫它的那種畫面（佈局加貨車型號）。 */
export function useScreenProfile(): ScreenProfile {
  const layout = useLive((state) => state.screenLayout)
  const truck = useLive((state) => state.truck)
  return useMemo(() => screenProfile(layout, truck), [layout, truck])
}

/** 要在車機四周畫的原廠邊條，如有。 */
export function useOemStrip(): OemStripId | null {
  const mode = useCabin((state) => state.oemMode)
  return resolveOemStrip(mode, useScreenProfile().oemStrip)
}
