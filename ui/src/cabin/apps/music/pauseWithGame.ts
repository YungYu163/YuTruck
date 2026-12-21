import { type MusicPlayer, pauseMusicWithGame } from '../musicWithGame'
import { appleMusic, pauseNow, playingNow, resumeNow, setVolume, skip, useAppleMusic } from './appleMusic'

/**
 * 把 Apple Music 登記成駕駛室的其中一個播放器，讓「跟隨遊戲暫停／
 * 恢復、同一時間只響一個、音量淡入淡出」那套共用邏輯（見
 * musicWithGame.ts 與 oneAtATime.ts）能統一指揮它。
 *
 * 這裡只做接線：每個能力都轉交 appleMusic.ts 的狀態層處理，
 * 本檔不保存任何自己的狀態。
 */

/** 播放狀態是否已「真正出聲」：在播，而且不是還在等聲音跟上。 */
function isSounding(playback: ReturnType<typeof useAppleMusic.getState>['playback']): boolean {
  return playback !== null && playback.playing && !playback.loading
}

export const appleMusicPlayer: MusicPlayer = {
  name: 'apple music',
  playingHere: playingNow,
  pauseHere: pauseNow,
  resumeHere: resumeNow,
  // 音量未知時回 null，讓共用邏輯知道不要亂動它。
  volume: () => useAppleMusic.getState().playback?.volume ?? null,
  // 直接下令主機改音量（0–1 換算成百分比），不經本機的節流路徑。
  sendVolume: (share) => appleMusic({ action: 'volume', percent: Math.round(share * 100) }),
  // 經本機狀態層改音量：畫面即時反映，並標記為「拖放完成」必送。
  setVolume: (share) => setVolume(share, true),
  skip,
  // 通知共用邏輯的時機：由「未出聲」變成「已出聲」的那一刻。
  // 剛按下播放時畫面已顯示播放中、但仍在 loading，淡入要等聲音
  // 真的出來才開始，所以不能只看 playing 旗標。
  subscribe: (changed) =>
    useAppleMusic.subscribe((music, before) => {
      changed(isSounding(music.playback) && !isSounding(before.playback))
    }),
}

/** 啟用「Apple Music 跟隨遊戲暫停／恢復」，回傳停止此行為的函式。 */
export function pauseAppleMusicWithGame(): () => void {
  return pauseMusicWithGame(appleMusicPlayer)
}
