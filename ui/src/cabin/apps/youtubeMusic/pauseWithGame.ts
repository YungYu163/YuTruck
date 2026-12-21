// 把 YouTube Music 接上車機共用的「跟隨遊戲」音樂機制：遊戲暫停、
// 切出視窗或車輛斷電時暫停，回到遊戲時繼續（見 musicWithGame.ts）。
// 本檔只是適配層，把共用機制要求的播放器形狀對應到 youtubeMusic.ts
// 的狀態與操作，不自帶任何播放邏輯。

import { type MusicPlayer, pauseMusicWithGame } from '../musicWithGame'
import { pauseNow, playingNow, resumeNow, setVolume, skip, useYouTubeMusic, youtubeMusic } from './youtubeMusic'

/** YouTube Music 作為車機眾多播放器之一的適配。 */
export const youtubeMusicPlayer: MusicPlayer = {
  name: 'youtube music',
  playingHere: playingNow,
  pauseHere: pauseNow,
  resumeHere: resumeNow,
  volume: () => useYouTubeMusic.getState().playback?.volume ?? null,
  // 淡入淡出用的即時音量：直接送往主機，不改寫使用者選定的音量，
  // 也不觸發保存。
  sendVolume: (share) => youtubeMusic({ action: 'volume', percent: Math.round(share * 100) }),
  // 使用者親手定的音量：走 setVolume，連同顯示與保存一併處理。
  setVolume: (share) => setVolume(share, true),
  skip,
  // 只報告「開始出聲」的轉變；共用機制據此判斷何時接管跟隨。
  subscribe: (changed) =>
    useYouTubeMusic.subscribe((music, before) => {
      changed(Boolean(music.playback?.playing && !before.playback?.playing))
    }),
}

/** 啟動 YouTube Music 跟隨遊戲；回傳停止跟隨的函式。 */
export function pauseYouTubeMusicWithGame(): () => void {
  return pauseMusicWithGame(youtubeMusicPlayer)
}
