import { useText } from '../../state/text'
import type { AppleMusicItem, AppleMusicTrack } from './appleMusic'

/**
 * 音樂各頁共用的呈現小工具：把一首歌整理成封面所需的資料、
 * 組出「種類 · 作者」一行，以及把秒數寫成播放器慣用的時間。
 */

/** 封面元件只需要這四項，不必把整個項目傳進去。 */
export type Covered = Pick<AppleMusicItem, 'name' | 'kind' | 'image' | 'color'>

/** 正在播放的歌，其封面以所屬專輯的名義顯示。 */
export function trackCover(track: AppleMusicTrack): Covered {
  const { album: name, image, color } = track
  return { name, kind: 'album', image, color }
}

/**
 * 回傳一個函式，把項目寫成一行小字：有作者時是「專輯 · 某某」，
 * 沒有作者時只寫種類本身。種類名稱跟隨介面語言。
 */
export function useKindLine() {
  const text = useText()
  return (item: AppleMusicItem): string => {
    const label = text.appleMusic.kinds[item.kind]
    return item.by ? [label, item.by].join(' · ') : label
  }
}

/** 秒數寫成 m:ss；負數與小數先截斷，秒位補零。 */
export function clock(seconds: number): string {
  const total = Math.floor(Math.max(0, seconds))
  const minute = Math.floor(total / 60)
  const second = total - minute * 60
  return `${minute}:${second < 10 ? '0' : ''}${second}`
}
