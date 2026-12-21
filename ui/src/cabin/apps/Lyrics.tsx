import { useEffect, useRef, type ReactNode } from 'react'
import type { Lyrics } from '../../shared/host'
import { lineAt } from './lyricsTime'

// 用戶自行捲動後，暫停跟隨的毫秒數；逾時才重新追上正在唱的行。
const HOLD_MS = 4000

// 歌詞區（音樂與 Spotify 等共用，外觀由呼叫方以 className 決定）：
// 同步歌詞逐行標示已唱／正在唱，正在唱的行保持在區高約三成處，點行即跳播；
// 未同步則以段落原樣列出。before／after 分別置於歌詞上下（如提示、版權行）。
export function LyricsLines({
  lyrics,
  position,
  onSeek,
  className,
  before,
  after,
}: {
  lyrics: Lyrics
  position: number
  onSeek(seconds: number): void
  className: string
  before?: ReactNode
  after?: ReactNode
}) {
  const scrollerRef = useRef<HTMLDivElement>(null)
  const holdUntil = useRef(0)
  const firstFollow = useRef(true)

  const current = lyrics.synced ? lineAt(lyrics.lines, position) : -1

  // 跟隨目前行：只捲本區，不帶動外層。首次定位直接跳到位，其後平滑捲動；
  // 用戶剛捲過（hold 未過）則不搶捲動位置。
  useEffect(() => {
    const scroller = scrollerRef.current
    if (!scroller || !lyrics.synced || performance.now() < holdUntil.current) return
    const line = scroller.querySelectorAll<HTMLElement>('.lyric')[Math.max(0, current)]
    if (!line) return
    const target = line.offsetTop - scroller.clientHeight * 0.3
    scroller.scrollTo({ top: Math.max(0, target), behavior: firstFollow.current ? 'auto' : 'smooth' })
    firstFollow.current = false
  }, [current, lyrics])

  const hold = () => {
    holdUntil.current = performance.now() + HOLD_MS
  }

  return (
    <div
      ref={scrollerRef}
      className={`lyrics ${className}`}
      dir={lyrics.rtl ? 'rtl' : undefined}
      onWheel={hold}
      onPointerDown={hold}
    >
      {before}
      {lyrics.lines.map((line, index) => {
        const classes = lineClasses(index, current, lyrics.synced, line.stanza)
        if (!lyrics.synced) {
          return (
            <p key={index} className={classes}>
              {line.text}
            </p>
          )
        }
        return (
          <button
            key={index}
            type="button"
            className={classes}
            onClick={() => {
              // 主動點行跳播：解除 hold，讓跟隨立即接手新位置。
              holdUntil.current = 0
              onSeek(line.start)
            }}
          >
            {line.text}
          </button>
        )
      })}
      {after}
    </div>
  )
}

// 單行 class：基礎 lyric，同步時加 now／sung，段首另加 stanza。
function lineClasses(index: number, current: number, synced: boolean, stanza: boolean | undefined): string {
  const parts = ['lyric']
  if (synced && index === current) parts.push('now')
  else if (synced && index < current) parts.push('sung')
  if (stanza) parts.push('stanza')
  return parts.join(' ')
}
