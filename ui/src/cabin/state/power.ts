// 畫面電源時序，由貨車電門推動：
//
//   off ──電門開──▶ splash ──SPLASH_MS──▶ connecting ──CONNECTING_MS──▶ on
//    ▲                                                                 │
//    └────────────────────────────── 電門關 ◀──────────────────────────┘
//
// splash 是貨車自己的開機畫面（品牌標誌），connecting 是車機連接中。
// 若第一次見到貨車時電門已開（程式或插件行車中途才啟動），跳過品牌
// 畫面、只做連接；不是貨車原廠畫面的（例如平板）同樣跳過——它沒有
// 貨車要開機。電門關閉時遊戲本身已藏起畫面，off 大多只是記帳。

export type PowerPhase = 'off' | 'splash' | 'connecting' | 'on'

export interface PowerState {
  phase: PowerPhase
  /** 目前階段何時開始（毫秒，用呼叫者的時鐘）。 */
  since: number
  /** 是否已觀察過電門狀態。 */
  observed: boolean
}

/**
 * 電門切換（`truckScreen`：是否貨車自己的畫面、會顯示品牌開機圖；
 * 不給就當是），或時鐘的一次滴答。
 */
export type PowerEvent =
  { type: 'electrics'; on: boolean; at: number; truckScreen?: boolean } | { type: 'tick'; at: number }

export const SPLASH_MS = 2400
export const CONNECTING_MS = 2600

export const INITIAL_POWER: PowerState = { phase: 'off', since: 0, observed: false }

/** 電門關閉：回到 off；本來已是 off 且觀察過的，原狀態不動。 */
function electricsOff(state: PowerState, at: number): PowerState {
  if (state.phase === 'off' && state.observed) return state
  return { phase: 'off', since: at, observed: true }
}

/** 電門開啟：已在開機途中或已亮著的只補上「觀察過」；由 off 起步才走時序。 */
function electricsOn(state: PowerState, event: { at: number; truckScreen?: boolean }): PowerState {
  if (state.phase !== 'off') return state.observed ? state : { ...state, observed: true }
  const showBrand = state.observed && event.truckScreen !== false
  return { phase: showBrand ? 'splash' : 'connecting', since: event.at, observed: true }
}

/**
 * 時鐘滴答：到了下一階段的時刻就推進。
 * 與 `nextPhaseAt` 用同一算法比對，保證為那一刻發出的滴答一定推進。
 */
function tick(state: PowerState, at: number): PowerState {
  const due = nextPhaseAt(state)
  if (due === null || at < due) return state
  return { ...state, phase: state.phase === 'splash' ? 'connecting' : 'on', since: at }
}

export function power(state: PowerState, event: PowerEvent): PowerState {
  if (event.type === 'tick') return tick(state, event.at)
  return event.on ? electricsOn(state, event) : electricsOff(state, event.at)
}

/** 目前階段何時自行推進（呼叫者的時鐘）；不會自行推進的回 `null`。 */
export function nextPhaseAt(state: PowerState): number | null {
  switch (state.phase) {
    case 'splash':
      return state.since + SPLASH_MS
    case 'connecting':
      return state.since + CONNECTING_MS
    default:
      return null
  }
}
