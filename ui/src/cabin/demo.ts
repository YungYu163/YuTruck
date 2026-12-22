// YestPlay 預覽橋接，為 YestPlay 而寫。
//
// 駕駛室頁面在同伴程式內以 ?demo 開啟時，本模組讓同伴程式操控該
// 預覽：電源、導航、點按、地圖來源、語言、外觀資產與動畫定格。
// 預覽會回報就緒狀態、路線變化與元素位置。
// 真正的貨車螢幕上 IS_DEMO 為 false，不會安裝任何東西。

import type { Customizations, IconStyle } from '../shared/customize'
import { IS_DEMO } from '../shared/host'
import { showMapAt } from './maps/mapData'
import type { AppId } from './state/apps'
import { setIcons, useLooks } from './state/looks'
import { buttonAt } from './shell/clickThrough'
import { routeKey } from './state/navigation'
import { go, useCabin, useLive } from './state/store'
import './demo.css'

export const DEMO_CHANNEL = 'yestplay-demo'

export type DemoCommand =
  | { type: 'power'; on: boolean }
  | { type: 'go'; to: 'home' | 'dashboard' | AppId }
  | { type: 'locate'; target: string; id: number }
  | { type: 'tap'; target: string }
  | { type: 'press'; x: number; y: number }
  | { type: 'map'; base: string | null; built: number | null }
  | { type: 'away'; away: boolean }
  | { type: 'yield'; on: boolean }
  | { type: 'language'; code: string }
  | {
      type: 'looks'
      custom: Customizations
      base: string
      wallpaper: string | null
      iconSet: string | null
      iconStyle: IconStyle
    }

export type DemoReport =
  | { type: 'ready' }
  | { type: 'located'; id: number; rect: { x: number; y: number; width: number; height: number } | null }
  | { type: 'route'; route: string }

function sendReport(report: DemoReport): void {
  window.parent.postMessage({ channel: DEMO_CHANNEL, ...report }, location.origin)
}

function handle(command: DemoCommand): void {
  switch (command.type) {
    case 'power':
      useCabin.setState({
        power: {
          phase: command.on ? 'connecting' : 'off',
          since: performance.now(),
          observed: true,
        },
      })
      break
    case 'go': {
      if (command.to === 'home') go({ type: 'showHome' })
      else if (command.to === 'dashboard') go({ type: 'showDashboard' })
      else {
        const fromHome = useCabin.getState().navigation.route.kind === 'home'
        go({ type: 'openApp', app: command.to }, fromHome ? 'home' : 'sidebar')
      }
      break
    }
    case 'locate': {
      const box = document.querySelector(command.target)?.getBoundingClientRect()
      sendReport({
        type: 'located',
        id: command.id,
        rect:
          box && box.width > 0
            ? { x: box.x, y: box.y, width: box.width, height: box.height }
            : null,
      })
      break
    }
    case 'tap':
      document.querySelector<HTMLElement>(command.target)?.click()
      break
    case 'press': {
      const hit = document
        .elementFromPoint(command.x, command.y)
        ?.closest<HTMLElement>('button, a, [role="button"], .app')
      ;(hit ?? buttonAt(command.x, command.y))?.click()
      break
    }
    case 'map':
      showMapAt(command.base, command.built)
      break
    case 'away':
      document.documentElement.toggleAttribute('data-away', command.away)
      break
    case 'yield':
      // 教學橫幅升起：主畫面圖示下移避讓（demo.css）。
      document.documentElement.toggleAttribute('data-yield', command.on)
      break
    case 'language':
      useLive.setState({ gameLanguage: command.code })
      break
    case 'looks':
      useLooks.setState({ custom: command.custom, base: command.base })
      setIcons({ iconSet: command.iconSet, iconStyle: command.iconStyle })
      if (command.wallpaper) useCabin.setState({ wallpaperId: command.wallpaper })
      break
  }
}

export function installDemo(): void {
  if (!IS_DEMO) return

  document.documentElement.classList.add('demo')
  document.addEventListener('contextmenu', (event) => event.preventDefault())

  const cabin = useCabin.getState()
  cabin.setAppearanceMode('dark')
  useCabin.setState({
    power: { phase: 'off', since: performance.now(), observed: true },
    navigation: { ...cabin.navigation, route: { kind: 'home' }, base: 'home' },
  })

  window.addEventListener('message', (event: MessageEvent) => {
    if (event.origin !== location.origin || event.source !== window.parent) return
    const data = event.data as ({ channel?: string } & DemoCommand) | null
    if (data?.channel === DEMO_CHANNEL) handle(data)
  })

  let lastRoute = routeKey(useCabin.getState().navigation.route)
  sendReport({ type: 'ready' })
  sendReport({ type: 'route', route: lastRoute })
  useCabin.subscribe((state) => {
    const route = routeKey(state.navigation.route)
    if (route !== lastRoute) {
      lastRoute = route
      sendReport({ type: 'route', route })
    }
  })
}
