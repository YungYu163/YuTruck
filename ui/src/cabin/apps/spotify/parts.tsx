// Spotify 各頁共用的小零件：封面、卡片與橫架、列表行、篩選膠囊，以及載入時的骨架屏。
// 視覺尺寸與深青配色由 spotify.css 的設計令牌統一控制，本檔只負責結構與行為；
// 所有 class 名稱維持不變，讓樣式表可以獨立調整字體大小與按鈕高度。
import type { CSSProperties, ReactNode } from 'react'
import { useText } from '../../state/text'
import { DownloadedGlyph, Equalizer, HeartGlyph, PinGlyph } from './glyphs'
import { clock, type Covered, trackCover, useKindLine, usePlaysFrom } from './look'
import { currentTrack, type SpotifyItem, type SpotifyTrack, useSpotify } from './spotify'

/* ------------------------------------------------------------------ 封面 */

// 藝人沒有圖片時，以名字首兩個詞的首字母作圓形封面。
function artistInitials(name: string): string {
  const letters: string[] = []
  for (const word of name.split(/\s+/)) {
    if (letters.length === 2) break
    if (/^\p{L}/u.test(word)) letters.push(word[0])
  }
  return letters.join('')
}

// 專輯沒有圖片時，用名字算出穩定的種子，決定裝飾形狀的位置；
// 同一張專輯每次出現的位置一致，不同專輯則各有不同。
function albumShape(name: string): CSSProperties {
  let seed = 3
  for (const letter of name) seed = (seed * 17 + letter.charCodeAt(0)) % 997
  return {
    '--x': `${20 + (seed % 60)}%`,
    '--y': `${25 + ((seed >> 2) % 50)}%`,
  } as CSSProperties
}

/**
 * 封面：有 Spotify 提供的圖片就直接顯示；沒有圖片（例如預覽資料）則按種類繪製——
 * 「已按讚的歌曲」是紫底愛心、藝人是圓形首字母、專輯是色塊形狀，其餘顯示名稱。
 * 藝人封面一律圓形，其餘方形。
 */
export function Cover({ item, className = '' }: { item: Covered; className?: string }) {
  const base = `sp-cover${item.kind === 'artist' ? ' round' : ''} ${className}`

  if (item.image) {
    return (
      <span className={base}>
        <img src={item.image} alt="" draggable={false} />
      </span>
    )
  }

  const colour = { '--cover': item.color } as CSSProperties
  switch (item.kind) {
    case 'liked':
      return (
        <span className={`${base} drawn liked`}>
          <HeartGlyph />
        </span>
      )
    case 'artist':
      return (
        <span className={`${base} drawn artist`} style={colour}>
          <b>{artistInitials(item.name)}</b>
        </span>
      )
    case 'album':
      return <span className={`${base} drawn album`} style={{ ...colour, ...albumShape(item.name) }} />
    default:
      return (
        <span className={`${base} drawn ${item.kind}`} style={colour}>
          <b>{item.name}</b>
        </span>
      )
  }
}

/* ------------------------------------------------------------ 卡片與橫架 */

/** 橫架上的一張卡：封面、名稱，以及簡介（沒有簡介時改顯示種類說明）。正在播放來源的名稱會亮起。 */
export function Card({ item, onOpen }: { item: SpotifyItem; onOpen(item: SpotifyItem): void }) {
  const kindLine = useKindLine()
  const { from } = usePlaysFrom(item.uri)
  const subtitle = item.description
    ? { className: 'sp-card-sub', words: item.description }
    : { className: 'sp-card-sub sp-card-kind', words: kindLine(item) }
  return (
    <button type="button" className="sp-card" onClick={() => onOpen(item)}>
      <Cover item={item} />
      <span className={from ? 'sp-card-name sp-on' : 'sp-card-name'}>{item.name}</span>
      <span className={subtitle.className}>{subtitle.words}</span>
    </button>
  )
}

/** 一列橫架：標題（右側可放「顯示全部」等操作）之下橫向排列卡片；沒有內容時整列不出現。 */
export function Shelf({
  title,
  items,
  onOpen,
  action,
}: {
  title: string
  items: SpotifyItem[]
  onOpen(item: SpotifyItem): void
  action?: ReactNode
}) {
  if (items.length === 0) return null
  return (
    <section className="sp-section">
      <div className="sp-section-head">
        <h3>{title}</h3>
        {action}
      </div>
      <div className="sp-shelf">
        {items.map((item) => (
          <Card key={item.uri} item={item} onOpen={onOpen} />
        ))}
      </div>
    </section>
  )
}

/* ---------------------------------------------------------------- 列表行 */

/**
 * 「你的音樂庫」與搜尋紀錄的一行：封面、名稱、種類說明（置頂與已下載會加小圖示）。
 * 行尾可再放額外按鈕（例如移除搜尋紀錄的交叉），與開啟按鈕分開，避免巢狀按鈕。
 */
export function ItemRow({
  item,
  onOpen,
  end,
}: {
  item: SpotifyItem
  onOpen(item: SpotifyItem): void
  end?: ReactNode
}) {
  const kindLine = useKindLine()
  const { from } = usePlaysFrom(item.uri)
  return (
    <div className="sp-row">
      <button type="button" className="sp-row-open" onClick={() => onOpen(item)}>
        <Cover item={item} />
        <span className="sp-row-text">
          <span className={from ? 'sp-row-name sp-on' : 'sp-row-name'}>{item.name}</span>
          <span className="sp-row-sub">
            {item.pinned && <PinGlyph />}
            {item.downloaded && <DownloadedGlyph />}
            <span>{kindLine(item)}</span>
          </span>
        </span>
      </button>
      {end}
    </div>
  )
}

// 歌曲行三種狀態用固定物件回傳，令 store 選擇器結果穩定，不會因每次新建物件而重複渲染。
const TRACK_PLAYING = { current: true, playing: true }
const TRACK_CURRENT = { current: true, playing: false }
const TRACK_OTHER = { current: false, playing: false }

/**
 * 歌單中的一首歌：編號（播放中換成律動條）、封面（歌單才顯示）、歌名與藝人、長度。
 * 按下即由該位置開始播放。沒有編號的列表中，播放標示改放在歌名右側。
 */
export function TrackRow({
  track,
  number,
  contextUri,
  cover,
  onPlay,
}: {
  track: SpotifyTrack
  number: number | null
  contextUri: string
  cover: boolean
  onPlay(): void
}) {
  const text = useText()
  const { current, playing } = useSpotify((state) => {
    // 只有播放來源正是這個列表、而且目前歌曲相同，才算「正在播這一首」。
    const now = state.playback?.context?.uri === contextUri ? currentTrack(state.playback) : null
    if (now?.uri !== track.uri) return TRACK_OTHER
    return state.playback!.playing ? TRACK_PLAYING : TRACK_CURRENT
  })
  const artists = track.artists.map((artist) => artist.name).join(', ')
  return (
    <button type="button" className={current ? 'sp-track sp-current' : 'sp-track'} onClick={onPlay}>
      {number !== null && <span className="sp-track-number">{current ? <Equalizer playing={playing} /> : number}</span>}
      {cover && <Cover item={trackCover(track)} />}
      <span className="sp-track-text">
        <span className="sp-track-name">{track.name}</span>
        <span className="sp-track-artists">
          {track.explicit && <span className="sp-explicit">{text.spotify.explicit}</span>}
          {artists}
        </span>
      </span>
      {number === null && current && <Equalizer playing={playing} />}
      <span className="sp-track-time">{clock(track.duration)}</span>
    </button>
  )
}

/* -------------------------------------------------------------- 篩選膠囊 */

/** 一排篩選膠囊；選中的一顆亮起。是否允許取消選取由呼叫端決定。 */
export function Chips<T extends string>({
  options,
  chosen,
  onChoose,
}: {
  options: readonly { id: T; label: string }[]
  chosen: T | null
  onChoose(id: T): void
}) {
  return (
    <div className="sp-chips">
      {options.map((option) => {
        const on = chosen === option.id
        return (
          <button
            key={option.id}
            type="button"
            className={on ? 'sp-chip on' : 'sp-chip'}
            aria-pressed={on}
            onClick={() => onChoose(option.id)}
          >
            {option.label}
          </button>
        )
      })}
    </div>
  )
}

/* -------------------------------------------------------------- 骨架屏 */

// 載入中先以灰色形狀佔位，形狀與正式內容對齊，資料到達時版面不跳動。
function repeat(count: number): number[] {
  return Array.from({ length: count }, (_, index) => index)
}

function SkeletonLine({ short = false }: { short?: boolean }) {
  return <span className={short ? 'sp-skel-line short' : 'sp-skel-line'} />
}

/** 首頁頂部八格捷徑載入中。 */
export function ShortcutsSkeleton() {
  return (
    <div className="sp-shortcuts sp-skeleton" role="progressbar">
      {repeat(8).map((index) => (
        <span key={index} className="sp-shortcut">
          <span className="sp-cover sp-skel" />
          <SkeletonLine />
        </span>
      ))}
    </div>
  )
}

/** 一列橫架載入中；藝人橫架傳入 round，封面佔位改為圓形。 */
export function ShelfSkeleton({ round = false }: { round?: boolean }) {
  return (
    <section className="sp-section sp-skeleton" role="progressbar">
      <div className="sp-section-head">
        <span className="sp-skel-line title" />
      </div>
      <div className="sp-shelf">
        {repeat(6).map((index) => (
          <span key={index} className="sp-card">
            <span className={round ? 'sp-cover round sp-skel' : 'sp-cover sp-skel'} />
            <SkeletonLine />
            <SkeletonLine short />
          </span>
        ))}
      </div>
    </section>
  )
}

/** 列表行載入中（音樂庫、搜尋結果）。 */
export function RowsSkeleton({ count = 8 }: { count?: number }) {
  return (
    <div className="sp-rows sp-skeleton" role="progressbar">
      {repeat(count).map((index) => (
        <div key={index} className="sp-row">
          <span className="sp-row-open">
            <span className="sp-cover sp-skel" />
            <span className="sp-row-text">
              <SkeletonLine />
              <SkeletonLine short />
            </span>
          </span>
        </div>
      ))}
    </div>
  )
}

/** 歌單／專輯／藝人頁載入中：先佔頁首，再佔歌曲列。 */
export function PageSkeleton({ round = false }: { round?: boolean }) {
  return (
    <div className="sp-scroll sp-page sp-skeleton" role="progressbar">
      <header className={round ? 'sp-header sp-artist-header' : 'sp-header'}>
        <span className={round ? 'sp-cover round sp-header-cover sp-skel' : 'sp-cover sp-header-cover sp-skel'} />
        <span className="sp-header-text">
          <SkeletonLine short />
          <span className="sp-skel-line big" />
          <SkeletonLine short />
        </span>
      </header>
      <div className="sp-tracks">
        {repeat(8).map((index) => (
          <span key={index} className="sp-track">
            <span className="sp-track-text">
              <SkeletonLine />
              <SkeletonLine short />
            </span>
          </span>
        ))}
      </div>
    </div>
  )
}

/** 「瀏覽全部」分類磚載入中。 */
export function BrowseSkeleton() {
  return (
    <div className="sp-browse sp-skeleton" role="progressbar">
      {repeat(12).map((index) => (
        <span key={index} className="sp-tile sp-skel" />
      ))}
    </div>
  )
}
