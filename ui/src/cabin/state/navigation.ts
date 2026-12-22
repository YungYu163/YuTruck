import { APP_IDS, type AppId, isReleasedApp } from './apps'

// 駕駛室導航：畫面現在在哪裏、最近用過甚麼、以及主畫面鍵的去向。
// 規則仿 CarPlay：由應用按主畫面鍵，回到打開它時的那個基地畫面；
// 在兩個基地之間按，則互換。

/** 畫面現在所在的位置。 */
export type Route = { kind: 'home' } | { kind: 'dashboard' } | { kind: 'app'; app: AppId }

/** 兩個可以打開應用的基地畫面。 */
export type BaseScreen = 'home' | 'dashboard'

export interface NavigationState {
  route: Route
  /** 應用按最近使用排序，最新在前；側欄每類取最近的一個（`sidebarApps`）。 */
  recents: AppId[]
  /** 主畫面與儀表板之中最後顯示的那個：主畫面鍵離開應用時去那裏。 */
  base: BaseScreen
}

export type NavigationAction =
  | { type: 'openApp'; app: AppId }
  /** 側欄的主畫面鍵，行為仿 CarPlay（見 `navigate`）。 */
  | { type: 'pressHome' }
  | { type: 'showDashboard' }
  /** 直接去主畫面本身（教學示範用），不論現在在哪裏。 */
  | { type: 'showHome' }

/**
 * 最近使用保留全部應用：側欄每個位置都要知道自己那類最近用的是哪個，
 * 不論其後開過多少其他應用。
 */
export const RECENTS_LIMIT = APP_IDS.length

/**
 * 側欄位置：每類一個，顯示該類最近用的——地圖、一個音樂應用、冷藏，
 * 第四個是設定。每格列出候選，第一個是未用過同類時的預設。
 */
const SIDEBAR_SLOTS: readonly (readonly AppId[])[] = [
  ['maps'],
  ['music', 'spotify', 'youtubeMusic', 'podcasts'],
  ['reefer'],
  ['settings'],
]

/** 側欄最多這麼多格；第四格（設定）只在畫面有空位時出現。 */
export const SIDEBAR_SLOT_COUNT = SIDEBAR_SLOTS.length

/** 一格現在顯示哪個：該類已推出、未被隱藏之中最近用的，沒有就用第一個。 */
function slotApp(
  slot: readonly AppId[],
  recents: readonly AppId[],
  hidden: ReadonlySet<AppId>,
): AppId | null {
  const available = slot.filter((app) => isReleasedApp(app) && !hidden.has(app))
  if (available.length === 0) return null
  return recents.find((app) => available.includes(app)) ?? available[0]
}

/** 側欄的應用：每格一個，最多 `room` 格。 */
export function sidebarApps(
  recents: readonly AppId[],
  room: number,
  hidden: ReadonlySet<AppId> = new Set(),
): AppId[] {
  const apps: AppId[] = []
  for (const slot of SIDEBAR_SLOTS) {
    const app = slotApp(slot, recents, hidden)
    if (app !== null) apps.push(app)
  }
  return apps.slice(0, Math.min(room, SIDEBAR_SLOT_COUNT))
}

export const INITIAL_NAVIGATION: NavigationState = {
  route: { kind: 'dashboard' },
  recents: ['maps', 'music', 'youtube', 'spotify', 'youtubeMusic'],
  base: 'dashboard',
}

/** 主畫面鍵按下去會去哪裏；它的圖標顯示的正是這個目的地。 */
export function homeButtonTarget(state: NavigationState): BaseScreen {
  if (state.route.kind === 'app') return state.base
  return state.route.kind === 'home' ? 'dashboard' : 'home'
}

/** 去某個基地畫面，並把它記成新的基地。 */
function goToBase(state: NavigationState, base: BaseScreen): NavigationState {
  return { ...state, route: { kind: base }, base }
}

/** 開啟應用：它同時跳到最近使用的最前。 */
function openApp(state: NavigationState, app: AppId): NavigationState {
  const recents = [app, ...state.recents.filter((recent) => recent !== app)]
  return { ...state, route: { kind: 'app', app }, recents: recents.slice(0, RECENTS_LIMIT) }
}

export function navigate(state: NavigationState, action: NavigationAction): NavigationState {
  switch (action.type) {
    case 'openApp':
      return openApp(state, action.app)
    case 'pressHome':
      return goToBase(state, homeButtonTarget(state))
    case 'showDashboard':
      return goToBase(state, 'dashboard')
    case 'showHome':
      return goToBase(state, 'home')
  }
}

/** 路線的穩定字串，例如用作 React key。 */
export function routeKey(route: Route): string {
  return route.kind === 'app' ? `app:${route.app}` : route.kind
}
