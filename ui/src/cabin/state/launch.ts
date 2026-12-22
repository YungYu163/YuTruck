import type { CSSProperties } from 'react'
import { create } from 'zustand'
import type { AppId } from './apps'
import type { Route } from './navigation'

// 應用開啟與關閉的動畫判定：應用由打開它的圖標長出來，關閉時縮回
// 主畫面或側欄圖標。原本建基於 View Transitions：瀏覽器拍下導航前後
// 兩張快照，帶相同轉場名的元素在兩張之間形變（圖標變應用視窗，或
// 反過來），動態在 shell/transitions.css。
// 注意：YestPlay v16 起快照會把駕駛室主區沖成白色（伴隨預覽正常、
// 側欄與底部正常、游標消失），所以實際導航不再拍快照、直接執行，
// 犧牲動畫換取看得見的畫面。下面的判定與狀態保留，令介面元件的
// 寫法不用改，日後恢復動畫也不必重接。

/** 玩家在哪裏按下去打開應用。 */
export type LaunchOrigin = 'home' | 'sidebar'

/** 一個正在圖標與全尺寸之間形變的應用視窗。 */
export interface Launch {
  app: AppId
  /** 它由哪個圖標長出來（`open`）或縮回哪個圖標（`close`）。 */
  origin: LaunchOrigin
  direction: 'open' | 'close'
}

/**
 * 這次導航要形變甚麼；`null` 表示普通交叉淡化（例如主畫面與儀表板互換）。
 * 開啟：目標是應用、有點擊來源、且不是本來已開著的同一個應用。
 * 關閉：由應用回到基地——回主畫面縮進主畫面圖標，回儀表板縮進側欄圖標。
 */
export function launchFor(before: Route, after: Route, origin: LaunchOrigin | null): Launch | null {
  if (after.kind === 'app') {
    const alreadyThere = before.kind === 'app' && before.app === after.app
    return origin !== null && !alreadyThere ? { app: after.app, origin, direction: 'open' } : null
  }
  if (before.kind === 'app') {
    return { app: before.app, origin: after.kind === 'home' ? 'home' : 'sidebar', direction: 'close' }
  }
  return null
}

/**
 * 畫面切換的種類，供其動態使用（shell/transitions.css 的
 * `html[data-transition]`）：應用開啟、關閉，或交叉淡化。
 * （主畫面與儀表板互換不經這裏，由 CabinApp 的 `Screens` 處理。）
 */
export type TransitionKind = 'open' | 'close' | 'switch'

export function transitionKind(launch: Launch | null): TransitionKind {
  return launch?.direction ?? 'switch'
}

/** 形變中的圖標與應用視窗共用的轉場名。 */
const APP_WINDOW = 'app-window'

/** 可以參與形變的元素：應用的圖標（主畫面或側欄），或它的視窗。 */
export type LaunchRole = { kind: 'icon'; origin: LaunchOrigin } | { kind: 'window' }

interface LaunchState {
  launch: Launch | null
  /** 正在準備哪張快照：導航前（`from`）或導航後（`to`）。 */
  phase: 'from' | 'to'
}

const useLaunch = create<LaunchState>()(() => ({ launch: null, phase: 'from' }))

/**
 * 這個元素是否正在準備的那張快照裏的形變者。開啟時圖標在導航前、
 * 視窗在導航後；關閉時相反。每張快照只容許一個元素帶轉場名。
 */
export function carriesLaunch(state: LaunchState, app: AppId, role: LaunchRole): boolean {
  const { launch, phase } = state
  if (!launch || launch.app !== app) return false
  const iconPhase = launch.direction === 'open' ? 'from' : 'to'
  const windowPhase = iconPhase === 'from' ? 'to' : 'from'
  return role.kind === 'icon'
    ? role.origin === launch.origin && phase === iconPhase
    : phase === windowPhase
}

/** 這個元素是否正在準備的那張快照裏的形變者（見 `carriesLaunch`）。 */
export function useCarriesLaunch(app: AppId, role: LaunchRole): boolean {
  return useLaunch((state) => carriesLaunch(state, app, role))
}

/** 圖標或應用視窗的樣式：參與形變期間帶共用轉場名。 */
export function useLaunchStyle(app: AppId, role: LaunchRole): CSSProperties | undefined {
  return useCarriesLaunch(app, role) ? LAUNCH_STYLE : undefined
}

/** 形變元素穿的樣式。 */
export const LAUNCH_STYLE: CSSProperties = { viewTransitionName: APP_WINDOW }

/** 正在播放的畫面切換；現行直接導航下恆為 `null`，保留給日後恢復動畫。 */
let running: ViewTransition | null = null

/**
 * 等沒有畫面切換在播放才呼叫 `next`：播放中的立即跳到結尾，`next`
 * 在其導航套用之後才跑，所以它看到的是目前畫面。多次呼叫按次序跑。
 */
export function afterRunningTransition(next: () => void): void {
  if (!running) {
    next()
    return
  }
  running.skipTransition()
  running.updateCallbackDone.catch(() => {}).finally(next)
}

/** 等現在播放中的畫面切換（如有）自然播完才呼叫 `next`，不催促它。 */
export function whenTransitionEnds(next: () => void): void {
  if (!running) {
    next()
    return
  }
  running.finished.catch(() => {}).finally(next)
}

/**
 * 以動畫轉場執行 `update`（一次導航）；`update` 必須同步改變畫面。
 * 現行不拍快照（見檔首）：清掉形變狀態後直接執行。應由
 * `afterRunningTransition` 啟動，令它由目前畫面開始。
 */
export function animateNavigation(launch: Launch | null, update: () => void): void {
  void launch
  useLaunch.setState({ launch: null, phase: 'from' })
  update()
}

/**
 * 以整屏交叉淡化執行 `update`（外觀切換），如手機切換深淺色：所有
 * 顏色、地圖與桌布一起淡。現行不拍快照，直接執行。
 */
export function animateAppearance(update: () => void): void {
  update()
}
