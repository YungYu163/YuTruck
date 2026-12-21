import { useEffect, useState } from 'react'
import type { MediaSource } from '../../../shared/media'
import { type ChangeDirection, MAX_COVER_WAIT_MS, readyToShow, TRACK_CHANGE_MS, trackKey } from './track'

/** 畫面上顯示的一首歌。 */
export interface ShownTrack {
  key: string
  /** 這首歌最新一次回報的狀態（位置、播放與否）。 */
  source: MediaSource
  /** 畫面用的封面；下一首封面未到時，先沿用上一首的。 */
  artwork: string | null
}

export interface TrackTransition {
  /** 目前顯示的歌；null 代表未在播放。 */
  shown: ShownTrack | null
  /** 換曲動畫期間滑出的那首；其 track 為 null 代表之前未在播放。
   *  沒有換曲動畫時整個 leaving 為 null。 */
  leaving: { track: ShownTrack | null } | null
  direction: ChangeDirection
}

/**
 * 決定音樂畫面顯示哪一首歌。
 *
 * 新歌不會一收到就換上：要等它的封面到齊（或它本來就沒有封面，
 * 或等候超過 MAX_COVER_WAIT_MS）才整體切換，令歌名、封面與背景
 * 同一刻一起變，不會先變文字、封面遲半拍（判定細節在 track.ts）。
 */
export function useTrackTransition(source: MediaSource | null, artwork: string | null): TrackTransition {
  const [shown, setShown] = useState<ShownTrack | null>(() =>
    source ? { key: trackKey(source), source, artwork } : null,
  )
  const [leaving, setLeaving] = useState<{ track: ShownTrack | null } | null>(null)
  const [direction, setDirection] = useState<ChangeDirection>('forward')
  // 哪一首歌的封面等候已經逾時。
  const [waitOver, setWaitOver] = useState<string | null>(null)

  const incomingKey = source ? trackKey(source) : null
  const shownKey = shown?.key ?? null

  // 在渲染期間調整狀態：顯示中的歌按以下規則跟隨傳入的歌。
  if (!source) {
    // 播放停止：目前一首滑出，回到未播放狀態。
    if (shown) {
      setLeaving({ track: shown })
      setDirection('forward')
      setShown(null)
    }
  } else if (incomingKey === shownKey && shown) {
    // 同一首歌：只更新位置、播放狀態，或遲到的封面。
    // 封面一時缺席不清除舊的，避免閃爍。
    const nextArtwork = artwork ?? shown.artwork
    if (source !== shown.source || nextArtwork !== shown.artwork) {
      setShown({ key: shown.key, source, artwork: nextArtwork })
    }
  } else if (incomingKey && readyToShow(source, artwork, waitOver === incomingKey)) {
    // 新歌已就緒：一次過切換。封面若仍未到，同一個播放程式
    // 便沿用上一首封面，換了程式則寧可留空，不張冠李戴。
    const sameApp = shown?.source.id === source.id
    setLeaving({ track: shown })
    setDirection('forward')
    setShown({
      key: incomingKey,
      source,
      artwork: artwork ?? (sameApp ? (shown?.artwork ?? null) : null),
    })
  }

  // 新歌封面只等一段時間，逾時便不等了。
  useEffect(() => {
    if (!incomingKey || incomingKey === shownKey) return
    const timer = setTimeout(() => setWaitOver(incomingKey), MAX_COVER_WAIT_MS)
    return () => clearTimeout(timer)
  }, [incomingKey, shownKey])

  // 滑出的舊歌在動畫完結後移除。
  useEffect(() => {
    if (!leaving) return
    const timer = setTimeout(() => setLeaving(null), TRACK_CHANGE_MS)
    return () => clearTimeout(timer)
  }, [leaving])

  return { shown, leaving, direction }
}
