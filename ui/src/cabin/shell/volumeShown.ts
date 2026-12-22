// 音量／亮度提示的顯示狀態：快捷鍵改動數值後短暫顯示，
// 之後自動收起；連續改動會重新計時，不會中途消失。

import { create } from 'zustand'

/** 最後一次改動後，提示維持顯示的時間（毫秒）。 */
const VISIBLE_MS = 1500

type HudKind = 'volume' | 'brightness'

/** 提示目前顯示的是音量還是亮度、其數值（0 至 1）與是否顯示中。 */
export const useVolumeHud = create<{ kind: 'volume' | 'brightness'; level: number; shown: boolean }>()(() => ({
  kind: 'volume',
  level: 0,
  shown: false,
}))

let hideTimer: ReturnType<typeof setTimeout> | undefined

/** 顯示指定種類與數值，並安排在一段時間後收起。 */
function present(kind: HudKind, level: number): void {
  clearTimeout(hideTimer)
  useVolumeHud.setState({ kind, level, shown: true })
  hideTimer = setTimeout(() => useVolumeHud.setState({ shown: false }), VISIBLE_MS)
}

/** 短暫顯示音量（0 至 1）：快捷鍵剛改動了它。 */
export function showVolume(volume: number): void {
  present('volume', volume)
}

/** 短暫顯示螢幕亮度（0 至 1），方式與音量相同。 */
export function showBrightness(level: number): void {
  present('brightness', level)
}
