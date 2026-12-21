import type { YouTubeState } from '../../../shared/host'
import { type MusicPlayer, pauseMusicWithGame } from '../musicWithGame'
import { command, nextVideo, play, positionNow, previousVideo, setVolume, useYouTube } from './youtube'

// YouTube 播放器狀態碼：1 播放中、3 緩衝中，兩者都算「正在播」。
const ACTIVE_STATES: ReadonlySet<number> = new Set([1, 3])

function isActive(state: YouTubeState | null): boolean {
  return state !== null && ACTIVE_STATES.has(state.state)
}

/** 上一首鍵的行為：已播超過五秒（或沒有上一支）就回到開頭，否則播上一支。 */
function skipBack(): void {
  const before = previousVideo()
  if (before && positionNow() <= 5) play(before, false)
  else command({ action: 'seek', seconds: 0 })
}

function skipForward(): void {
  const next = nextVideo()
  if (next) play(next, false)
}

/** 把 YouTube 包裝成駕駛室共用的播放器介面，供「同時只播一個」與隨遊戲暫停使用。 */
export const youtubePlayer: MusicPlayer = {
  name: 'youtube',
  playingHere: () => isActive(useYouTube.getState().state),
  pauseHere: () => command({ action: 'pause' }),
  resumeHere: () => command({ action: 'play' }),
  // 對外以 0–1 比例表示音量；靜音時為零。
  volume: () => {
    const { volume, muted } = useYouTube.getState()
    return muted ? 0 : volume / 100
  },
  sendVolume: (share) => command({ action: 'volume', percent: Math.round(share * 100) }),
  setVolume: (share) => setVolume(share * 100),
  skip: (direction) => (direction === 1 ? skipForward() : skipBack()),
  subscribe: (changed) =>
    useYouTube.subscribe((youtube, before) => changed(isActive(youtube.state) && !isActive(before.state))),
}

/**
 * 讓 YouTube 隨遊戲進出前景暫停／續播，含緩衝中途車輛斷電的情況。
 * 回傳停止監聽的函數。
 */
export function pauseYouTubeWithGame(): () => void {
  return pauseMusicWithGame(youtubePlayer)
}
