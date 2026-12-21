import { useText } from '../../state/text'
import type { SpotifyItem, SpotifyTrack } from './spotify'
import { useSpotify } from './spotify'

/** 各頁共用的顯示小工具：封面資料、種類說明行、播放來源判斷、時間格式。 */

/** 畫封面所需的最小資料。 */
export type Covered = Pick<SpotifyItem, 'name' | 'kind' | 'image' | 'color'>

// 播放來源三態用固定物件回傳，令 selector 結果參照穩定、不觸發多餘重繪。
const FROM_AND_PLAYING = { from: true, playing: true }
const FROM_BUT_PAUSED = { from: true, playing: false }
const ELSEWHERE = { from: false, playing: false }

/** 歌曲的封面以其所屬專輯呈現。 */
export function trackCover(track: SpotifyTrack): Covered {
  const { album, image, color } = track
  return { name: album.name, kind: 'album', image, color }
}

/**
 * 種類說明行，例如「播放清單 • Spotify」、「專輯 • 某樂隊」、「藝人」、
 * 「播放清單 • 128 首歌曲」：有歌曲數目時以數目取代作者欄。
 */
export function useKindLine() {
  const text = useText()
  return (item: SpotifyItem): string => {
    const label = text.spotify.kinds[item.kind === 'track' ? 'song' : item.kind]
    const tail = item.songs !== undefined ? text.spotify.songCount(item.songs) : item.by
    return tail ? `${label} • ${tail}` : label
  }
}

/** 現正播放的是否來自這個播放清單／專輯／藝人，以及是否正在播放。 */
export function usePlaysFrom(uri: string): { from: boolean; playing: boolean } {
  return useSpotify((state) => {
    if (state.playback?.context?.uri !== uri) return ELSEWHERE
    return state.playback.playing ? FROM_AND_PLAYING : FROM_BUT_PAUSED
  })
}

/** 秒數格式化為 m:ss，負數當作 0。 */
export function clock(seconds: number): string {
  const whole = Math.max(0, Math.floor(seconds))
  const minutes = Math.floor(whole / 60)
  const rest = whole % 60
  return `${minutes}:${rest < 10 ? '0' : ''}${rest}`
}
