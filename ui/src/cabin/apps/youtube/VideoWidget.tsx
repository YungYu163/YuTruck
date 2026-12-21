import { useEffect, useState } from 'react'
import { go } from '../../state/store'
import { useText } from '../../state/text'
import { FullScreenGlyph, NextGlyph, PauseGlyph, PlayGlyph, PreviousGlyph } from './glyphs'
import { OverVideo, VideoHole } from './VideoHole'
import { comingUp, command, nextVideo, play, positionNow, previousVideo, useYouTube } from './youtube'

// 最後一次操作後，控制列停留的時間（毫秒）。
const CONTROLS_LINGER_MS = 3000
// 播放超過此秒數時，「上一首」先回到本片開頭而非跳到前一片。
const RESTART_AFTER_SECONDS = 5

/**
 * 儀表板的「正在播放」小工具：有影片播放時整張卡只顯示畫面（填滿並裁切）。
 * 按一下畫面浮出標題與控制（上一首、播放／暫停、下一首、全螢幕），
 * 播放中一段時間無操作便自動收起。
 */
export function VideoWidget() {
  const text = useText()
  const current = useYouTube((store) => store.current)
  const playing = useYouTube((store) => store.state?.state === 1 && store.state.video === store.current?.video)
  const hasNext = useYouTube((store) => comingUp(store).length > 0)
  const [controlsVisible, setControlsVisible] = useState(false)
  // 操作次數計數：每次操作遞增，令自動收起的計時重新開始。
  const [interactions, setInteractions] = useState(0)

  const showControls = () => {
    setControlsVisible(true)
    setInteractions((count) => count + 1)
  }

  // 播放中才自動收起；暫停時控制列保留，方便繼續操作。
  useEffect(() => {
    if (!controlsVisible || !playing) return
    const timer = setTimeout(() => setControlsVisible(false), CONTROLS_LINGER_MS)
    return () => clearTimeout(timer)
  }, [controlsVisible, playing, interactions])

  const goPrevious = () => {
    showControls()
    const before = previousVideo()
    if (positionNow() > RESTART_AFTER_SECONDS || !before) command({ action: 'seek', seconds: 0 })
    else play(before, false)
  }

  const togglePlayback = () => {
    showControls()
    command({ action: playing ? 'pause' : 'play' })
  }

  const goNext = () => {
    showControls()
    const next = nextVideo()
    if (next) play(next, false)
  }

  // 進入 YouTube 應用程式，並指示它直接開在正在播放的影片上。
  const openFullScreen = () => {
    useYouTube.setState({ returnToPlayer: true })
    go({ type: 'openApp', app: 'youtube' })
  }

  return (
    <article className="widget now-playing yt-widget" aria-label={current?.title}>
      <VideoHole className="yt-widget-video" crop />
      <OverVideo>
        <div
          className={controlsVisible ? 'yt-widget-over shown' : 'yt-widget-over'}
          onPointerDown={(event) => {
            // 只回應按在畫面本身的觸碰：浮出控制列，或將已浮出的收起。
            if (event.target !== event.currentTarget) return
            if (controlsVisible) setControlsVisible(false)
            else showControls()
          }}
        >
          {controlsVisible && current && (
            <>
              <span className="yt-widget-title">{current.title}</span>
              <div className="yt-widget-controls">
                <button type="button" aria-label={text.previous} onClick={goPrevious}>
                  <PreviousGlyph />
                </button>
                <button
                  type="button"
                  className="main"
                  aria-label={playing ? text.pause : text.play}
                  onClick={togglePlayback}
                >
                  {playing ? <PauseGlyph /> : <PlayGlyph />}
                </button>
                <button type="button" aria-label={text.next} disabled={!hasNext} onClick={goNext}>
                  <NextGlyph />
                </button>
              </div>
              <button
                type="button"
                className="yt-widget-full"
                aria-label={text.youtube.fullScreen}
                onClick={openFullScreen}
              >
                <FullScreenGlyph />
              </button>
            </>
          )}
        </div>
      </OverVideo>
    </article>
  )
}
