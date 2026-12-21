/** 遊戲進出前景時，影片應採取的動作；null 表示不介入。 */
export type WithGame = 'pause' | 'play' | null

/**
 * 離開遊戲（選單、說明畫面或視窗隱藏）時暫停正在播的影片；回到遊戲時
 * 只續播「被這套邏輯暫停」的那次，玩家自己按暫停的不會被自動播回。
 * 車輛電源關閉時不續播（螢幕已暗），但暫停照常執行。
 */
export function withGame(
  away: boolean,
  wasAway: boolean,
  playing: boolean,
  paused: boolean,
  powered: boolean,
): WithGame {
  const justLeft = away && !wasAway
  const justReturned = !away && wasAway
  if (justLeft && playing) return 'pause'
  if (justReturned && paused && powered) return 'play'
  return null
}

/** 車輛電源是否剛由開轉關：此刻停播，且之後不自動恢復。 */
export function poweredOff(wasOff: boolean, off: boolean): boolean {
  return off && !wasOff
}
