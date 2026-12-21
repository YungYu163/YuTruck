import type { MediaSource } from '../../../shared/media'

/**
 * 切歌時畫面如何換場。
 *
 * 播放器通常先宣佈「新歌來了」，封面圖卻遲一步才到。若文字先換、
 * 封面後換，畫面會閃一下不一致的組合。因此做法是：先等封面
 * （最多等 `MAX_COVER_WAIT_MS`），到齊或逾時後才一次過換掉——
 * 文字滑動、封面與背景交叉淡化，全部同步發生。音樂 app 與
 * 儀表板的「正在播放」共用這套規則。
 */

/** 等新歌封面的上限（毫秒）；逾時便不等了，直接換場。 */
export const MAX_COVER_WAIT_MS = 1200

/** 換場動畫的長度（毫秒），須與 trackChange.css 的 --track-change 一致。 */
export const TRACK_CHANGE_MS = 480

/** 切歌方向：往下一首，或回到上一首。 */
export type ChangeDirection = 'forward' | 'backward'

/**
 * 一首歌的身分鍵。來源程式、歌名、歌手、專輯四者有任何不同，
 * 就當作另一首歌——同一首歌換個 app 播放，也算切歌。播放進度、
 * 播放／暫停狀態不在鍵內，進度推進不會誤觸換場。
 */
export function trackKey(source: MediaSource): string {
  return [source.id, source.title, source.artist, source.album].join('\n')
}

/**
 * 新歌是否可以上畫面了：等候時間已過、封面已經到手、或者這首歌
 * 根本沒有封面——三者任一成立即可換場。
 */
export function readyToShow(incoming: MediaSource, artwork: string | null, waitOver: boolean): boolean {
  if (waitOver) return true
  if (artwork !== null) return true
  return incoming.artwork === null
}
