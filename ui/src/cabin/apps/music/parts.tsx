import { type CSSProperties, type ReactNode, useState } from 'react'
import { useText } from '../../state/text'
import {
  type AppleMusicItem,
  type AppleMusicSection,
  type AppleMusicTrack,
  currentTrack,
  openItem,
  openView,
  playFrom,
  useAppleMusic,
} from './appleMusic'
import { ChevronRightGlyph, NoteGlyph, RadioGlyph } from './glyphs'
import { type Covered, trackCover } from './look'

// 本檔放各頁共用的小件：封面、卡片、橫向貨架、歌曲行，以及載入與失敗狀態。
// 頁面本身只負責取資料和排版，重複出現的樣子一律收在這裡，避免各頁各寫一套。

/** 貨架一排最多先露多少張卡，其餘要按「查看全部」才看得到。 */
const SHELF_MOST = 12
/** 歌曲貨架同樣先露十二首，判斷有沒有更多時亦用同一個數。 */
const SONG_MOST = 12

/** 封面底色經 CSS 變數交給樣式表，圖片未到或沒有圖片時都靠它墊底。 */
function coverStyle(color: string): CSSProperties {
  return { '--cover': color } as CSSProperties
}

/** 藝人沒有相片時，用名字頭兩個詞的首字母作圓形封面的內容。 */
function initialsOf(name: string): string {
  const letters: string[] = []
  for (const word of name.split(/\s+/)) {
    if (letters.length === 2) break
    if (/^\p{L}/u.test(word)) letters.push(word[0])
  }
  return letters.join('')
}

/** 沒有封面圖時畫出來的內容，依種類分四種樣子。 */
function DrawnCover({ item }: { item: Covered }) {
  if (item.kind === 'artist') return <b className="am-initials">{initialsOf(item.name)}</b>
  if (item.kind === 'playlist' || item.kind === 'curator') return <b>{item.name}</b>
  return item.kind === 'station' ? <RadioGlyph size={44} /> : <NoteGlyph size={44} />
}

/**
 * 封面本體。有圖就顯示圖；沒有圖（例如預覽資料）就在底色上畫一個替代圖案：
 * 藝人是圓形加首字母，歌單與策展人寫名字，電台畫發射塔，其餘畫音符。
 */
export function Cover({ item, className = '' }: { item: Covered; className?: string }) {
  const named = item.kind === 'playlist' || item.kind === 'curator'
  const classes = [
    'am-cover',
    item.kind === 'artist' ? 'round' : '',
    item.image ? '' : 'drawn',
    !item.image && named ? 'named' : '',
    className,
  ]
    .filter(Boolean)
    .join(' ')
  return (
    <span className={classes} style={coverStyle(item.color)}>
      {item.image ? <img src={item.image} alt="" draggable={false} /> : <DrawnCover item={item} />}
    </span>
  )
}

/** 露骨內容的「E」標記，讀屏會讀出它的意思。 */
export function Explicit() {
  const text = useText()
  return (
    <span className="am-explicit" role="img" aria-label={text.appleMusic.explicit}>
      E
    </span>
  )
}

/** 貨架上的卡：封面、名稱，藝人以外再加一行出處；按下打開該項目。 */
export function Tile({ item }: { item: AppleMusicItem }) {
  const artist = item.kind === 'artist'
  return (
    <button type="button" className={artist ? 'am-tile artist' : 'am-tile'} onClick={() => openItem(item)}>
      <Cover item={item} />
      <span className="am-tile-name">
        {item.name}
        {item.explicit && <Explicit />}
      </span>
      {!artist && item.by && <span className="am-tile-by">{item.by}</span>}
    </button>
  )
}

/** 大卡的圖區：優先用編輯部給的寬圖，載入失敗就退回普通封面；附註壓在圖上。 */
function HeroArt({ item }: { item: AppleMusicItem }) {
  const [broken, setBroken] = useState(false)
  return (
    <span className="am-hero-art" style={coverStyle(item.color)}>
      {item.wide && !broken ? (
        <img src={item.wide} alt="" draggable={false} onError={() => setBroken(true)} />
      ) : (
        <Cover item={item} className="am-hero-cover" />
      )}
      {item.note && <span className="am-hero-note">{item.note}</span>}
    </span>
  )
}

/** 新推出與電台開頭的大卡：小標籤、名稱、出處在上，寬圖在下，整張可按。 */
export function HeroCard({ item }: { item: AppleMusicItem }) {
  const text = useText()
  const label = item.live ? text.appleMusic.live : (item.label ?? '')
  const by = item.kind === 'station' ? text.appleMusic.kinds.station : item.by
  return (
    <button type="button" className="am-hero" onClick={() => openItem(item)}>
      <span className="am-hero-label">{label}</span>
      <span className="am-hero-name">{item.name}</span>
      <span className="am-hero-by">{by}</span>
      <HeroArt item={item} />
    </button>
  )
}

/** 區塊標題。給了 onAll 就整行可按，右邊多一個箭嘴，表示還有更多可看。 */
export function SectionHead({ title, onAll }: { title: string; onAll?(): void }) {
  if (!title) return null
  if (!onAll) {
    return (
      <div className="am-section-head">
        <h2>{title}</h2>
      </div>
    )
  }
  return (
    <button type="button" className="am-section-head" onClick={onAll}>
      <h2>{title}</h2>
      <ChevronRightGlyph size={30} />
    </button>
  )
}

/** 大卡貨架：不設上限，全部橫排。 */
function HeroShelf({ section, name }: { section: AppleMusicSection; name: string }) {
  return (
    <section className="am-section">
      <SectionHead title={name} />
      <div className="am-shelf am-heroes">
        {section.items.map((item, i) => (
          <HeroCard key={`${item.id}:${i}`} item={item} />
        ))}
      </div>
    </section>
  )
}

/** 歌曲貨架：以欄排布，先露十二首，按哪首就由哪首起播整個清單。 */
function SongShelf({ section, name, onAll }: { section: AppleMusicSection; name: string; onAll?: () => void }) {
  return (
    <section className="am-section">
      <SectionHead title={name} onAll={onAll} />
      <div className="am-shelf am-song-columns">
        {section.songs.slice(0, SONG_MOST).map((track, i) => (
          <SongRow key={`${track.id}:${i}`} track={track} onPlay={() => playSongs(section.songs, i)} cover />
        ))}
      </div>
    </section>
  )
}

/** 一般卡片貨架；「最近播放」用較大的卡，其餘用標準尺寸。 */
function TileShelf({ section, name, onAll }: { section: AppleMusicSection; name: string; onAll?: () => void }) {
  return (
    <section className="am-section">
      <SectionHead title={name} onAll={onAll} />
      <div className={section.style === 'recent' ? 'am-shelf am-recent' : 'am-shelf'}>
        {section.items.slice(0, SHELF_MOST).map((item, i) => (
          <Tile key={`${item.id}:${i}`} item={item} />
        ))}
      </div>
    </section>
  )
}

/**
 * 一個內容區塊。標題可由呼叫方覆寫（例如「最近播放」在本地命名）；
 * 內容多過貨架容量時，標題行會帶「查看全部」，打開整區的頁面。
 */
export function Section({ section, title }: { section: AppleMusicSection; title?: string }) {
  const name = title ?? section.title
  const hasMore = section.items.length > SHELF_MOST || section.songs.length > SONG_MOST
  const onAll = hasMore ? () => openView({ kind: 'section', section: { ...section, title: name } }) : undefined
  if (section.style === 'hero') return <HeroShelf section={section} name={name} />
  if (section.style === 'songs') return <SongShelf section={section} name={name} onAll={onAll} />
  return <TileShelf section={section} name={name} onAll={onAll} />
}

/** 正在播放的四條音量棒；暫停時停住不動，只留形狀提示這是當前一首。 */
export function Bars({ playing }: { playing: boolean }) {
  return (
    <span className={playing ? 'am-bars playing' : 'am-bars'} aria-hidden>
      <i />
      <i />
      <i />
      <i />
    </span>
  )
}

/** 清單裡的歌按下去，就以整個清單作播放佇列，由按的那首開始。 */
function playSongs(songs: AppleMusicTrack[], index: number): void {
  playFrom(null, songs, index)
}

/**
 * 這首歌是不是正在播的那首。給了 contextId 就只認同一個出處
 * （例如同一張專輯頁），免得其他清單裡的同名歌也亮起來。
 */
function usePlayingSong(track: AppleMusicTrack, contextId: string | null): 'playing' | 'paused' | null {
  return useAppleMusic((state) => {
    const playback = state.playback
    if (!playback) return null
    if (contextId && playback.context?.id !== contextId) return null
    if (currentTrack(playback)?.id !== track.id) return null
    return playback.playing ? 'playing' : 'paused'
  })
}

/** 歌曲行左邊的格：有封面就放封面，否則放專輯內的編號；播放中換成音量棒。 */
function SongLead({
  track,
  cover,
  number,
  state,
}: {
  track: AppleMusicTrack
  cover: boolean
  number: number | null
  state: 'playing' | 'paused' | null
}) {
  if (cover) {
    return (
      <span className="am-song-cover">
        <Cover item={trackCover(track)} />
        {state && <Bars playing={state === 'playing'} />}
      </span>
    )
  }
  return <span className="am-song-number">{state ? <Bars playing={state === 'playing'} /> : number}</span>
}

/**
 * 清單裡的一首歌：封面或編號、歌名、歌手，尾部可再放附加內容（例如時長或客串歌手）。
 * 有編號的專輯行不重複寫歌手，除非本來就以封面呈現。
 */
export function SongRow({
  track,
  onPlay,
  cover = false,
  number = null,
  contextId = null,
  end,
}: {
  track: AppleMusicTrack
  onPlay(): void
  cover?: boolean
  number?: number | null
  contextId?: string | null
  end?: ReactNode
}) {
  const state = usePlayingSong(track, contextId)
  return (
    <button type="button" className={state ? 'am-song am-current' : 'am-song'} onClick={onPlay}>
      <SongLead track={track} cover={cover} number={number} state={state} />
      <span className="am-song-text">
        <span className="am-song-name">
          {track.name}
          {track.explicit && <Explicit />}
        </span>
        {(cover || !number) && <span className="am-song-by">{track.artist}</span>}
      </span>
      {end}
    </button>
  )
}

/** 資料取不到時的整頁提示，附一個重試按鈕。 */
export function Failed({ onRetry }: { onRetry(): void }) {
  const text = useText()
  return (
    <div className="am-failed">
      <p>{text.appleMusic.failed}</p>
      <button type="button" className="am-pill" onClick={onRetry}>
        {text.appleMusic.tryAgain}
      </button>
    </div>
  )
}

/** 資料未到時的轉圈提示。 */
export function Loading() {
  return (
    <div className="am-loading">
      <span className="am-spinner" aria-hidden />
    </div>
  )
}
