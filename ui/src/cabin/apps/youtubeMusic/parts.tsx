// YouTube Music 各頁共用的零件：封面、卡片、歌曲列、貨架區段、
// 情緒按鈕，以及載入中／載入失敗的佔位。全部只負責呈現與把點擊
// 交回 youtubeMusic 的動作，不自存狀態。
import type { CSSProperties, ReactNode } from 'react'
import { useText } from '../../state/text'
import { EqualizerGlyph, MoreGlyph, PlayGlyph } from './glyphs'
import {
  type YouTubeMusicItem,
  type YouTubeMusicSection,
  openItem,
  openView,
  play,
  useYouTubeMusic,
} from './youtubeMusic'

// ── 封面 ────────────────────────────────────────────────────────────────────

/** 無圖封面的底色色相：由標題推算，同一標題永遠同色。 */
function hueOf(title: string): number {
  return [...title].reduce((hash, char) => (hash * 31 + char.charCodeAt(0)) % 360, 0)
}

/** 無圖封面上的縮寫：取頭兩個以字母開頭的詞的首字母。 */
function initialsOf(title: string): string {
  return title
    .split(/\s+/)
    .filter((word) => /^\p{L}/u.test(word))
    .slice(0, 2)
    .map((word) => word[0])
    .join('')
}

/**
 * 封面：有圖用圖（歌手／頻道裁圓形，其餘方形，影片圖亦裁方形顯示）；
 * 無圖（預覽資料）則以標題色相畫底、縮寫置中。
 * className 供呼叫方指定尺寸位置（如迷你播放器、全屏封面）。
 */
export function Cover({
  item,
  className = '',
}: {
  item: Pick<YouTubeMusicItem, 'title' | 'kind' | 'image'>
  className?: string
}) {
  const round = item.kind === 'artist' || item.kind === 'channel'
  const classes = `ytm-cover${round ? ' round' : ''} ${className}`
  if (!item.image) {
    return (
      <span className={`${classes} drawn`} style={{ '--hue': hueOf(item.title) } as CSSProperties}>
        <b>{initialsOf(item.title)}</b>
      </span>
    )
  }
  return (
    <span className={classes}>
      <img src={item.image} alt="" draggable={false} loading="lazy" />
    </span>
  )
}

/** 露骨內容標記「E」。 */
export function Explicit() {
  return (
    <span className="ytm-explicit" aria-label="Explicit">
      E
    </span>
  )
}

// ── 卡片與歌曲列 ────────────────────────────────────────────────────────────

/**
 * 貨架卡片：封面、標題（露骨標記在前）、副行。
 * 專輯／播放清單若可直接播放，封面上加播放鍵，按下即播而不入頁；
 * 按卡片其餘位置則開啟該項目。
 */
export function Card({ item }: { item: YouTubeMusicItem }) {
  const playableList = (item.kind === 'album' || item.kind === 'playlist') && item.play
  return (
    <div
      role="button"
      tabIndex={0}
      className={item.kind === 'artist' ? 'ytm-card artist' : 'ytm-card'}
      onClick={() => openItem(item)}
    >
      <span className="ytm-card-cover">
        <Cover item={item} />
        {playableList && (
          <button
            type="button"
            className="ytm-card-play"
            aria-label={item.title}
            onClick={(event) => {
              event.stopPropagation()
              play(item)
            }}
          >
            <PlayGlyph size={30} />
          </button>
        )}
      </span>
      <span className="ytm-card-title">
        {item.explicit && <Explicit />}
        {item.title}
      </span>
      {item.subtitle && <span className="ytm-card-sub">{item.subtitle}</span>}
    </div>
  )
}

/** 這首歌是否正是播放中的一首，及其播放／暫停狀態；不是則回 null。 */
function usePlaying(video: string | undefined): 'playing' | 'paused' | null {
  return useYouTubeMusic((state) => {
    const { playback } = state
    if (!video || playback?.track.video !== video) return null
    return playback.playing ? 'playing' : 'paused'
  })
}

/**
 * 歌曲列：左邊封面（專輯頁改顯示曲目編號），播放中覆上均衡器標記；
 * 中間歌名與副行（露骨標記在副行前）；歌曲類項目右邊有更多選單鍵。
 * 按列開啟／播放該項目，選單鍵獨立不觸發開啟。
 */
export function SongRow({ item, number }: { item: YouTubeMusicItem; number?: string }) {
  const text = useText()
  const playing = usePlaying(item.video)
  const hasMenu = item.kind === 'song' || item.kind === 'video' || item.kind === 'episode'
  return (
    <div role="button" tabIndex={0} className={playing ? 'ytm-row now' : 'ytm-row'} onClick={() => openItem(item)}>
      {number !== undefined ? (
        <span className="ytm-row-number">{playing ? <EqualizerGlyph size={22} /> : number}</span>
      ) : (
        <span className="ytm-row-cover">
          <Cover item={item} />
          {playing && (
            <span className={`ytm-row-playing ${playing}`}>
              <EqualizerGlyph size={24} />
            </span>
          )}
        </span>
      )}
      <span className="ytm-row-text">
        <span className="ytm-row-title">{item.title}</span>
        <span className="ytm-row-sub">
          {item.explicit && <Explicit />}
          {item.subtitle}
        </span>
      </span>
      {hasMenu && (
        <button
          type="button"
          className="ytm-round small ytm-row-more"
          aria-label={text.youtubeMusic.moreActions}
          onClick={(event) => {
            event.stopPropagation()
            useYouTubeMusic.setState({ menu: item })
          }}
        >
          <MoreGlyph size={24} />
        </button>
      )}
    </div>
  )
}

/** 情緒／類型按鈕：名稱置中，左側色帶用該項目自帶的顏色（無則透明）。 */
export function MoodButton({ item }: { item: YouTubeMusicItem }) {
  return (
    <button
      type="button"
      className="ytm-mood"
      style={{ '--mood': item.color ?? 'transparent' } as CSSProperties}
      onClick={() => openItem(item)}
    >
      {item.title}
    </button>
  )
}

// ── 貨架區段 ────────────────────────────────────────────────────────────────

/** 區段標題列：小字引言、標題、以及通往完整清單的「更多」鍵。 */
export function SectionHead({ section }: { section: YouTubeMusicSection }) {
  const text = useText()
  const { more } = section
  if (!section.title && !section.strapline) return null
  return (
    <header className="ytm-section-head">
      <span className="ytm-section-titles">
        {section.strapline && <span className="ytm-strapline">{section.strapline}</span>}
        {section.title && <h2>{section.title}</h2>}
      </span>
      {more && (
        <button
          type="button"
          className="ytm-pill outline"
          onClick={() => openView({ kind: 'browse', title: section.title, page: more })}
        >
          {text.youtubeMusic.more}
        </button>
      )}
    </header>
  )
}

/** 把清單按固定每組數量切開（快速精選每欄四首）。 */
function chunked<T>(items: T[], size: number): T[][] {
  const groups: T[][] = []
  items.forEach((item, index) => {
    if (index % size === 0) groups.push([])
    groups[groups.length - 1].push(item)
  })
  return groups
}

/** 歌曲列的 key：優先用影片編號，無則用標題，再加位置防重名。 */
const rowKey = (item: YouTubeMusicItem, at: number) => `${item.video ?? item.title}-${at}`

/** 各種區段樣式的內容渲染；未列明的樣式（一般貨架）走卡片橫排。 */
const SECTION_BODIES: Partial<Record<YouTubeMusicSection['style'], (section: YouTubeMusicSection) => ReactNode>> = {
  // 快速精選：四首一欄，橫向捲動。
  columns: (section) => (
    <div className="ytm-columns">
      {chunked(section.items, 4).map((column, index) => (
        <div key={index} className="ytm-column">
          {column.map((item, at) => (
            <SongRow key={rowKey(item, at)} item={item} number={item.rank || undefined} />
          ))}
        </div>
      ))}
    </div>
  ),
  // 歌曲清單：一列一首直排（有排名時以排名作編號）。
  songs: (section) => (
    <div className="ytm-songs">
      {section.items.map((item, index) => (
        <SongRow key={rowKey(item, index)} item={item} number={item.rank || undefined} />
      ))}
    </div>
  ),
  // 情緒按鈕群：格狀與逐行兩種排法，差別只在容器樣式。
  moods: (section) => <div className="ytm-moods">{moodButtons(section)}</div>,
  moodRows: (section) => <div className="ytm-mood-rows">{moodButtons(section)}</div>,
  // 關於文字：純段落。
  about: (section) => <p className="ytm-about">{section.text}</p>,
}

/** 情緒按鈕清單，供格狀／逐行兩種容器共用。 */
function moodButtons(section: YouTubeMusicSection): ReactNode {
  return section.items.map((item, index) => <MoodButton key={`${item.title}-${index}`} item={item} />)
}

/** 一般貨架：卡片橫排。 */
function shelfBody(section: YouTubeMusicSection): ReactNode {
  return (
    <div className="ytm-shelf">
      {section.items.map((item, index) => (
        <Card key={`${item.browse?.id ?? item.video ?? item.title}-${index}`} item={item} />
      ))}
    </div>
  )
}

/** 一個貨架區段：標題列加按樣式渲染的內容；樣式名同時作容器修飾類。 */
export function Section({ section }: { section: YouTubeMusicSection }) {
  const body = (SECTION_BODIES[section.style] ?? shelfBody)(section)
  return (
    <section className={`ytm-section ${section.style}`}>
      <SectionHead section={section} />
      {body}
    </section>
  )
}

// ── 載入佔位與失敗 ──────────────────────────────────────────────────────────

/** 骨架中的一列歌曲形狀。 */
function SkeletonRow() {
  return (
    <div className="ytm-row">
      <span className="ytm-row-cover">
        <span className="ytm-cover ytm-skeleton-block" />
      </span>
      <span className="ytm-row-text">
        <span className="ytm-skeleton-line" />
        <span className="ytm-skeleton-line short" />
      </span>
    </div>
  )
}

/** 骨架中的一張卡片形狀。 */
function SkeletonCard() {
  return (
    <div className="ytm-card">
      <span className="ytm-card-cover">
        <span className="ytm-cover ytm-skeleton-block" />
      </span>
      <span className="ytm-skeleton-line" />
      <span className="ytm-skeleton-line short" />
    </div>
  )
}

/**
 * 頁面載入中的骨架：數個區段的灰色形狀，呼吸閃動。
 * rows 為真時每段是歌曲列形狀，否則是卡片貨架形狀。
 */
export function Skeletons({ shelves = 3, rows = false }: { shelves?: number; rows?: boolean }) {
  return (
    <div className="ytm-skeletons" role="progressbar">
      {Array.from({ length: shelves }, (_, index) => (
        <section key={index} className="ytm-section">
          <span className="ytm-skeleton-line title" />
          {rows ? (
            <div className="ytm-songs">
              {Array.from({ length: 5 }, (_, at) => (
                <SkeletonRow key={at} />
              ))}
            </div>
          ) : (
            <div className="ytm-shelf">
              {Array.from({ length: 6 }, (_, at) => (
                <SkeletonCard key={at} />
              ))}
            </div>
          )}
        </section>
      ))}
    </div>
  )
}

/** 載入失敗：說明一句，附重試鍵。 */
export function Failed({ onRetry }: { onRetry(): void }) {
  const text = useText()
  return (
    <div className="ytm-failed">
      <p>{text.youtubeMusic.failed}</p>
      <button type="button" className="ytm-pill" onClick={onRetry}>
        {text.youtubeMusic.tryAgain}
      </button>
    </div>
  )
}
