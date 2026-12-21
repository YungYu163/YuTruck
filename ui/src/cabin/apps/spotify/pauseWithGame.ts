import { type MusicPlayer, pauseMusicWithGame } from '../musicWithGame'
import { pauseHere, playingHere, resumeHere, setVolume, skip, spotify, useSpotify } from './spotify'

/**
 * 把 Spotify 接入駕駛室的共用播放器介面（見 musicWithGame.ts、oneAtATime.ts）：
 * 只管在本機播放的音樂，經 Spotify Connect 在手機等其他裝置播放的不在此列。
 * 播放狀態以頁內播放器即時回報為準；淡入淡出在頁內播放器做，
 * Spotify 本身的音量（每步都要往返其伺服器）維持玩家所選不動。
 */

/** 本機播放裝置的音量；不在本機播放或裝置不接受設定時為 null。 */
function localVolume(): number | null {
  const { playback } = useSpotify.getState()
  return playback && playback.here !== false ? playback.volume : null
}

export const spotifyPlayer: MusicPlayer = {
  name: 'spotify',
  playingHere,
  pauseHere,
  resumeHere,
  volume: localVolume,
  // 淡出比例換算成頁內播放器的相對電平：目標音量除以玩家所選音量。
  sendVolume: (share) => {
    const chosen = localVolume()
    spotify({ action: 'fade', level: chosen ? Math.min(1, share / chosen) : 1 })
  },
  setVolume: (share) => setVolume(share, true),
  skip,
  // 只在「由停轉播且在本機」時通知 started=true，其餘變化通知 false。
  subscribe: (changed) =>
    useSpotify.subscribe((now, before) => {
      const justStartedHere = Boolean(now.playing && !before.playing && now.playback?.here !== false)
      changed(justStartedHere)
    }),
}

/** Spotify 隨遊戲暫停／恢復；回傳停止此聯動的函式。 */
export function pauseSpotifyWithGame(): () => void {
  return pauseMusicWithGame(spotifyPlayer)
}
