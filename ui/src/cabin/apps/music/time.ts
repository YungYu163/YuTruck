/**
 * 歌曲時間的計算基礎。
 *
 * 播放器不會每毫秒都回報進度，而是給一個「錨點」：在某個時刻（`at`，
 * 以 `performance.now()` 計）歌曲播到第幾秒（`position`）。畫面要顯示
 * 現在的進度時，再由錨點往前推算。Apple Music 與 YouTube Music 共用
 * 這套約定，所以抽成獨立小模組。
 */
export interface Timed {
  /** 是否處於播放狀態（暫停時進度凍結）。 */
  playing: boolean
  /** 已要求播放、但聲音尚未真正出來：進度同樣凍結，等它跟上。 */
  loading: boolean
  /** 錨點時刻的進度，單位秒。 */
  position: number
  /** 錨點時刻，`performance.now()` 的讀數。 */
  at: number
  /** 歌曲總長，單位秒；進度永遠不越過它。 */
  duration: number
}

/**
 * 推算此刻播到第幾秒。
 *
 * `now` 是畫面時鐘最近一次跳動的讀數，它可能比錨點還舊（例如剛由
 * 暫停恢復、而進度條的時鐘還停在暫停之前）。這種情況下進度不應
 * 倒退，所以經過時間下限取零。
 */
export function positionOf(playback: Timed, now = performance.now()): number {
  const capped = (seconds: number) => Math.min(seconds, playback.duration)
  if (!playback.playing || playback.loading) return capped(playback.position)
  const elapsedSeconds = Math.max(0, now - playback.at) / 1000
  return capped(playback.position + elapsedSeconds)
}
