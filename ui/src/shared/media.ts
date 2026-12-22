/**
 * 音樂播放器的現正播放狀態（Apple Music、Spotify、YouTube Music），
 * 供儀表板的現正播放小工具顯示與控制。
 */

export type MusicService = 'appleMusic' | 'spotify' | 'youTubeMusic'

export interface MediaSource {
  /** 播放器的識別碼（例如 `yestplay-apple-music`）。 */
  id: string
  service: MusicService

  title: string
  artist: string
  album: string
  /** 曲目封面的鍵值；沒有封面時為 `null`。 */
  artwork: string | null

  status: 'playing' | 'paused' | 'stopped'
  /** 在 `positionAt`（Unix 毫秒）一刻的播放位置；播放中時時鐘由此往前走。 */
  positionMs: number
  positionAt: number
  durationMs: number

  /** 此播放器支援的控制。 */
  controls: {
    playPause: boolean
    next: boolean
    previous: boolean
    shuffle: boolean
    repeat: boolean
  }
  shuffle: boolean | null
  repeat: 'off' | 'track' | 'list' | null
}

export type MediaAction = 'playPause' | 'next' | 'previous' | 'toggleShuffle' | 'cycleRepeat'
