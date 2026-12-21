// YestPlay 房間內的車機螢幕介面：各步驟如何操控螢幕、
// 螢幕投射的光色，以及游標在螢幕上示範操作的巡演。

import { createContext, useContext, useEffect } from 'react'
import type { DemoCommand } from '../../cabin/demo'
import type { AppId } from '../../cabin/state/apps'
import type { Banner } from './TruckScreen'
import type { Rect } from './useDemo'

/** 螢幕依顯示內容投射到房間的光色。 */
export const GLOW = {
  boot: 'oklch(0.72 0.1 250)',
  home: 'oklch(0.6 0.17 285)',
  scan: 'oklch(0.65 0.17 245)',
  maps: 'oklch(0.7 0.13 165)',
  music: 'oklch(0.62 0.21 15)',
  youtube: 'oklch(0.58 0.22 28)',
  spotify: 'oklch(0.66 0.17 150)',
  weather: 'oklch(0.66 0.13 232)',
  dashboard: 'oklch(0.64 0.15 240)',
}

/** 步驟操控螢幕的全部手段。 */
export interface Screen {
  send(command: DemoCommand): void
  /** 把螢幕帶到指定頁面（每個步驟只帶一次，見 useScreenAt）。 */
  go(route: 'home' | 'dashboard' | AppId): void
  locate(target: string): Promise<Rect | null>
  ready: boolean
  banner(banner: Banner | null): void
  scan(on: boolean): void
  glow(colour: string): void
  cursor(cursor: { x: number; y: number; pressing: boolean } | null): void
  /** 螢幕關機再開機，重播開機動畫。 */
  reboot(): void
  powered: boolean
  leaving: boolean
  /** 螢幕移往新位置還需多少毫秒才大致停定（0 代表已就位）。 */
  settling(): number
}

export const ScreenContext = createContext<Screen | null>(null)

export function useScreen(): Screen {
  const screen = useContext(ScreenContext)
  if (!screen) throw new Error('outside the onboarding')
  return screen
}

/**
 * 把螢幕安置到步驟所需狀態：停定後前往 route 並換上 glow 光色；
 * 橫幅則隨內容變化即時更新。
 */
export function useScreenAt(route: 'home' | 'dashboard' | AppId, glow: string, banner: Banner | null) {
  const screen = useScreen()
  const bannerKey = JSON.stringify(banner)

  useEffect(() => {
    // 等螢幕移到位才切換頁面與光色。
    const timer = window.setTimeout(() => {
      screen.go(route)
      screen.glow(glow)
    }, screen.settling())
    return () => window.clearTimeout(timer)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [route, glow, screen.ready])

  useEffect(() => {
    screen.banner(banner)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [bannerKey])
}

// 巡演令地圖縮放了多少格（每按一次放大 +1）。
// 地圖在步驟之間保留縮放程度；若巡演中途被打斷而留下縮放，
// 下一次巡演開始前要先回復，否則會越縮越偏。
let mapZoom = 0

/** 游標在螢幕頁面內要按的元素（CSS 選擇器）。 */
export const ON_SCREEN = {
  app: (app: AppId) => `.app[data-app="${app}"]`,
  icon: (app: AppId) => `.app[data-app="${app}"] img`,
  homeButton: '.sidebar-button.home-button',
  page: (page: number) => `.home-dot:nth-child(${page})`,
  zoomIn: '.map-control[data-control="zoom-in"]',
  zoomOut: '.map-control[data-control="zoom-out"]',
}

/**
 * 巡演中的一次按壓：游標移到 on（未指定則移到 tap 本身），
 * 按下 tap，螢幕換上 glow 光色，然後停留 then 毫秒。
 */
export interface Press {
  tap: string
  on?: string
  glow?: string
  then?: number
}

/**
 * 游標示範巡演：步驟顯示期間不斷循環，逐次把游標移到目標、
 * 按下去，讓真正的車機頁面作出反應（開啟應用、翻頁、縮放地圖）。
 * 目標不在螢幕上的一次會跳過。
 */
export function useTour(presses: Press[] | null, startAfter = 1200) {
  const screen = useScreen()
  const pressesKey = presses ? JSON.stringify(presses) : ''

  useEffect(() => {
    if (!presses) return
    let active = true
    const pause = (ms: number) => new Promise((resolve) => window.setTimeout(resolve, ms))

    // 若本次巡演涉及地圖縮放，先把上次中斷巡演留下的縮放逐格回復。
    const restoreMapZoom = async () => {
      const touchesZoom = presses.some((press) => press.tap === ON_SCREEN.zoomIn || press.tap === ON_SCREEN.zoomOut)
      if (!touchesZoom) return
      while (active && mapZoom !== 0) {
        screen.send({ type: 'tap', target: mapZoom < 0 ? ON_SCREEN.zoomIn : ON_SCREEN.zoomOut })
        mapZoom += mapZoom < 0 ? 1 : -1
        await pause(350)
      }
    }

    const runTour = async () => {
      await pause(startAfter)
      await restoreMapZoom()

      let previousTarget = ''
      while (active) {
        for (const press of presses) {
          if (!active) return
          const target = press.on ?? press.tap
          const rect = await screen.locate(target)
          if (!active) return
          if (!rect) {
            await pause(400)
            continue
          }

          const centre = { x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 }
          screen.cursor({ ...centre, pressing: false })
          // 移到新目標需時；重按同一目標則幾乎不用等。
          await pause(target === previousTarget ? 260 : 1100)
          previousTarget = target
          if (!active) return

          screen.cursor({ ...centre, pressing: true })
          await pause(150)
          if (!active) return

          screen.send({ type: 'tap', target: press.tap })
          if (press.tap === ON_SCREEN.zoomIn) mapZoom += 1
          if (press.tap === ON_SCREEN.zoomOut) mapZoom -= 1
          if (press.glow) screen.glow(press.glow)
          screen.cursor({ ...centre, pressing: false })
          await pause(press.then ?? 1800)
        }
      }
    }

    runTour()
    return () => {
      active = false
      screen.cursor(null)
    }
    // 以按壓清單內容為準重新啟動巡演。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pressesKey])
}

/** 由主畫面開啟一個應用，再經側欄主頁按鈕返回。 */
export function openAndClose(app: AppId, glow: string): Press[] {
  return [
    { tap: ON_SCREEN.app(app), on: ON_SCREEN.icon(app), glow, then: 2800 },
    { tap: ON_SCREEN.homeButton, glow: GLOW.home, then: 1500 },
  ]
}
