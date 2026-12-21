import type { ReactNode } from 'react'
import './trackChange.css'
import type { ShownTrack, TrackTransition } from './useTrackTransition'

/**
 * 一首歌的文字行（由 render 繪出；傳入 null 代表未在播放）。
 * 換曲時舊行滑出、新行滑入，方向由 transition 決定。
 *
 * 全程用 span，因此可以放進按鈕裏面。className 修飾整個疊層，
 * layerClassName 修飾每一首歌的那一層。
 */
export function TrackSlide(props: {
  transition: TrackTransition
  className: string
  layerClassName: string
  render(track: ShownTrack | null): ReactNode
}) {
  const { transition, className, layerClassName, render } = props
  const { shown, leaving, direction } = transition

  const layerClass = (state: 'entering' | 'leaving' | null): string =>
    state ? `track-slide-layer ${layerClassName} ${state}` : `track-slide-layer ${layerClassName}`

  return (
    <span className={`track-slide ${direction} ${className}`}>
      {leaving ? (
        <span key={`out:${leaving.track?.key ?? 'none'}`} className={layerClass('leaving')}>
          {render(leaving.track)}
        </span>
      ) : null}
      <span key={shown?.key ?? 'none'} className={layerClass(leaving ? 'entering' : null)}>
        {render(shown)}
      </span>
    </span>
  )
}
