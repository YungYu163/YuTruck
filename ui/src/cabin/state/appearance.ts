// 駕駛室畫面的深淺外觀：固定深色、固定淺色，或跟隨貨車環境自動切換。

export type Appearance = 'dark' | 'light'

/** 玩家在設定選的模式；`auto` 交給下面的環境判斷決定。 */
export type AppearanceMode = 'auto' | Appearance

/** 自動模式的夜間窗口，以遊戲時鐘的當日分鐘計：晚上八時起，至清晨六時半止。 */
export const NIGHT_STARTS = 20 * 60
export const NIGHT_ENDS = 6 * 60 + 30

export interface AppearanceConditions {
  /** 遊戲時間（自第 0 日起的分鐘，來自遙測）；未連上遊戲時為 `null`。 */
  gameTime: number | null
  /** 近光燈是否亮著（黃昏、雨天、隧道都會開燈）。 */
  lowBeam: boolean
}

const MINUTES_PER_DAY = 1440

/** 把任意遊戲分鐘摺回當日範圍，再看是否落在夜間窗口內。 */
export function isNight(gameTime: number): boolean {
  const minuteOfDay = ((gameTime % MINUTES_PER_DAY) + MINUTES_PER_DAY) % MINUTES_PER_DAY
  return minuteOfDay >= NIGHT_STARTS || minuteOfDay < NIGHT_ENDS
}

/** 自動模式當下是被甚麼條件推動的，方便日後在介面說明原因。 */
export type AutoReason = 'daylight' | 'night' | 'headlights' | 'no-game'

export function autoReason(conditions: AppearanceConditions): AutoReason {
  if (conditions.gameTime === null) return 'no-game'
  if (isNight(conditions.gameTime)) return 'night'
  return conditions.lowBeam ? 'headlights' : 'daylight'
}

/**
 * 實際要用的外觀。固定模式原樣採用；自動模式只在日光下用淺色，
 * 夜間、開燈或未連上遊戲一律深色——畫面畢竟坐在駕駛室裏。
 */
export function resolveAppearance(mode: AppearanceMode, conditions: AppearanceConditions): Appearance {
  if (mode !== 'auto') return mode
  return autoReason(conditions) === 'daylight' ? 'light' : 'dark'
}
