import { type LiveState, useCabin, useLive } from '../state/store'
import { fadeOutAndPause, playAndFadeIn } from './fade'
import { poweredOff, withGame } from './youtube/withGame'

/**
 * 音樂跟隨遊戲的共用接線（各音樂 app 共用同一套規則，判定沿用 youtube/withGame）：
 * 玩家離開遊戲時，在本機播著的音樂淡出暫停；回來時只恢復「被我們暫停」的那個，
 * 玩家自己暫停的不擅自續播。貨車電門關閉則立即停（不淡出），
 * 電門關著期間新開始的播放也即時暫停。在別處播的音樂（例如手機）不受影響。
 */
export interface MusicPlayer {
  /** 名稱：淡變以此區分每個播放器，互不干擾。 */
  name: string
  /** 是否正在本機播放。 */
  playingHere(): boolean
  pauseHere(): void
  resumeHere(): void
  /** 玩家選定的音量（0 至 1）；無可設定的音量時為 `null`。 */
  volume(): number | null
  /** 只改當下實際音量，不改選定值：淡變用。 */
  sendVolume(share: number): void
  /** 改選定音量，如同拖動它自己的滑桿：按鍵用。 */
  setVolume(share: number): void
  /** 上一首（-1）／下一首（1），同它自己的按鈕（上一首在開頭數秒內是重播本首）。 */
  skip(direction: 1 | -1): void
  /** 音樂狀態變化時呼叫；`started` 表示剛在本機開始播放。回傳取消訂閱函式。 */
  subscribe(changed: (started: boolean) => void): () => void
}

/**
 * 是否已離開遊戲：遊戲視窗不顯示（最小化；在前景與否不計），
 * 或遊戲暫停且選單還在（選單一消失即視為回來，遊戲本身稍後才回報運作中）。
 */
function awayFromGame(live: LiveState): boolean {
  const pausedWithMenu = (live.telemetry?.paused ?? false) && !live.menuGone
  return pausedWithMenu || !live.gameShown
}

/** 電門是否已確認關閉（首次遙測未到之前不算關閉）。 */
function electricsOff(): boolean {
  const { power } = useCabin.getState()
  return power.observed && power.phase === 'off'
}

/** 開始讓 `player` 跟隨遊戲與電門；回傳停止跟隨的函式。 */
export function pauseMusicWithGame(player: MusicPlayer): () => void {
  let pausedByUs = false

  const stopLive = useLive.subscribe((live, before) => {
    const away = awayFromGame(live)
    const wasAway = awayFromGame(before)
    if (away === wasAway) return
    const verdict = withGame(away, wasAway, player.playingHere(), pausedByUs, !electricsOff())
    if (verdict === 'pause') {
      fadeOutAndPause(player)
      pausedByUs = true
    } else if (verdict === 'play') {
      playAndFadeIn(player)
    }
    // 回到遊戲後清掉標記：下次離開重新判定，不沿用這次的暫停。
    if (!away) pausedByUs = false
  })

  const stopCabin = useCabin.subscribe((cabin, before) => {
    if (!poweredOff(before.power.phase === 'off', cabin.power.phase === 'off')) return
    // 電門一關立即停，不淡出，之後也不自動續播。
    if (player.playingHere()) player.pauseHere()
    pausedByUs = false
  })

  const stopPlayer = player.subscribe((started) => {
    if (started && electricsOff()) player.pauseHere()
  })

  return () => {
    stopLive()
    stopCabin()
    stopPlayer()
  }
}
