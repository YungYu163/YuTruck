import { type CSSProperties, type ReactNode, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import { TextField } from '../../keyboard/TextField'
import { useText } from '../../state/text'
import {
  addToLibrary,
  type AppleMusicItem,
  type AppleMusicSection,
  type AppleMusicShelf,
  type AppleMusicTrack,
  clearRecent,
  type LibraryLook,
  openArtist,
  openItem,
  openView,
  playFrom,
  remember,
  setLibraryLook,
  signIn,
  useAccount,
  useAdded,
  useAppleMusic,
  useAsked,
  useShownAgain,
  type View,
} from './appleMusic'
import {
  AllGlyph,
  CheckGlyph,
  ChevronRightGlyph,
  FilterGlyph,
  GridGlyph,
  LibraryGlyph,
  ListGlyph,
  MoreGlyph,
  NoteGlyph,
  PlayGlyph,
  PlusGlyph,
  SearchGlyph,
  ShuffleGlyph,
  StarGlyph,
} from './glyphs'
import { useKindLine } from './look'
import { Cover, Explicit, Failed, Loading, Section, SongRow, Tile } from './parts'

// 音樂 app 的所有頁面：五個分頁各自的頁（首頁、新推出、電台、資料庫、搜尋），
// 以及疊在分頁之上的頁（專輯、藝人、分類、搜尋結果、資料庫清單、區塊全部）。
// 共用的卡片與歌曲行在 parts.tsx，這裡負責向 Apple Music 提問並把答案排成頁。

type Text = ReturnType<typeof useText>

/** 可捲動的頁面骨架，頂部可帶一個大標題。 */
function Scroll({ title, children }: { title?: string; children: ReactNode }) {
  return (
    <div className="am-scroll">
      {title && <h1 className="am-title">{title}</h1>}
      {children}
    </div>
  )
}

/**
 * 「問了，等答案」的通用外殼：未到顯示轉圈，失敗顯示重試，
 * 答案到了才把內容交給呼叫方排版。標題在三種狀態下都保留。
 */
function Answered<T>({
  asked,
  title,
  children,
}: {
  asked: { answer: T | null; failed: boolean; retry(): void }
  title?: string
  children(answer: T): ReactNode
}) {
  if (asked.failed || !asked.answer) {
    return <Scroll title={title}>{asked.failed ? <Failed onRetry={asked.retry} /> : <Loading />}</Scroll>
  }
  return <>{children(asked.answer)}</>
}

/** 一串內容區塊；「最近播放」那區的標題在本地命名，不用 Apple 給的名字。 */
function Sections({ sections }: { sections: AppleMusicSection[] }) {
  const text = useText()
  return (
    <>
      {sections.map((section, i) => (
        <Section
          key={`${section.title}:${i}`}
          section={section}
          title={section.style === 'recent' ? text.appleMusic.recentlyPlayed : undefined}
        />
      ))}
    </>
  )
}

/** 未登入時首頁與資料庫頂部的邀請卡：說明加登入按鈕，登入進行中時換一句提示。 */
function Pitch({ title, text: words }: { title: string; text: string }) {
  const text = useText()
  const signingIn = useAppleMusic((state) => state.signingIn)
  return (
    <div className="am-pitch">
      <span className="am-pitch-mark" aria-hidden>
        <NoteGlyph size={52} />
      </span>
      <div className="am-pitch-text">
        <h2>{title}</h2>
        <p>{signingIn ? text.appleMusic.finishOnPc : words}</p>
      </div>
      <button type="button" className="am-pill key" onClick={signIn} disabled={signingIn}>
        {text.appleMusic.signIn}
      </button>
    </div>
  )
}

/** 播放與隨機播放並排的兩個按鈕，專輯頁與資料庫歌曲清單共用。 */
function PlayButtons({
  playLabel,
  shuffleLabel,
  disabled = false,
  onPlay,
  onShuffle,
}: {
  playLabel: string
  shuffleLabel: string
  disabled?: boolean
  onPlay(): void
  onShuffle(): void
}) {
  return (
    <>
      <button type="button" className="am-pill key" disabled={disabled} onClick={onPlay}>
        <PlayGlyph size={26} />
        {playLabel}
      </button>
      <button type="button" className="am-pill key" disabled={disabled} onClick={onShuffle}>
        <ShuffleGlyph size={26} />
        {shuffleLabel}
      </button>
    </>
  )
}

/**
 * 首頁。已登入時顯示個人化的區塊，而且每次重新露面都再問一次，
 * 因為「最近播放」會隨著使用而變；未登入時先邀請登入，下面照樣放新推出內容；
 * 還不知道登入狀態時先轉圈，不要閃一下錯誤的畫面。
 */
export function Home({ shown }: { shown: boolean }) {
  const text = useText()
  const account = useAccount()
  const asked = useAsked(account === 'in' ? { ask: 'home' } : null, useShownAgain(shown))
  const latest = useAsked(account === 'out' ? { ask: 'new' } : null)
  const title = text.appleMusic.tabs.home
  if (account === 'unknown') {
    return (
      <Scroll title={title}>
        <Loading />
      </Scroll>
    )
  }
  if (account === 'out') {
    return (
      <Scroll title={title}>
        <Pitch title={text.appleMusic.homePitch.title} text={text.appleMusic.homePitch.text} />
        {latest.answer && <Sections sections={latest.answer.sections} />}
      </Scroll>
    )
  }
  return (
    <Answered asked={asked} title={title}>
      {(page) => (
        <Scroll title={title}>
          {page.sections.length === 0 && <p className="am-empty">{text.appleMusic.empty}</p>}
          <Sections sections={page.sections} />
        </Scroll>
      )}
    </Answered>
  )
}

/** 新推出：編輯部挑選的最新內容，未登入也可看。 */
export function New() {
  const text = useText()
  const asked = useAsked({ ask: 'new' })
  const title = text.appleMusic.tabs.new
  return (
    <Answered asked={asked} title={title}>
      {(page) => (
        <Scroll title={title}>
          <Sections sections={page.sections} />
        </Scroll>
      )}
    </Answered>
  )
}

/** 電台：直播與電台節目，未登入也可看。 */
export function Radio() {
  const text = useText()
  const asked = useAsked({ ask: 'radio' })
  const title = text.appleMusic.tabs.radio
  return (
    <Answered asked={asked} title={title}>
      {(page) => (
        <Scroll title={title}>
          <Sections sections={dedupe(page.sections)} />
        </Scroll>
      )}
    </Answered>
  )
}

/** 電台頁開頭的大卡會在第二排重複出現一次，同一區只留第一次。 */
function dedupe(sections: AppleMusicSection[]): AppleMusicSection[] {
  const seen = new Set<string>()
  return sections.filter((section) => {
    const first = section.items[0]?.id ?? section.songs[0]?.id ?? section.title
    const key = `${section.style}:${first}`
    if (seen.has(key)) return false
    seen.add(key)
    return true
  })
}

/** 資料庫入口列的四個清單，順序固定。 */
const SHELVES: AppleMusicShelf[] = ['playlists', 'artists', 'albums', 'songs']

/** 資料庫清單的名稱；「最近加入」不是入口列的一格，只在標題與後備情況出現。 */
function shelfName(text: Text, shelf: AppleMusicShelf): string {
  const words = text.appleMusic
  switch (shelf) {
    case 'playlists':
      return words.playlists
    case 'artists':
      return words.artists
    case 'albums':
      return words.albums
    case 'songs':
      return words.songs
    default:
      return words.recentlyAdded
  }
}

/** 入口列每行的圖示：歌曲用音符，其餘用資料庫圖示，顏色由樣式表統一。 */
function LibraryRowGlyph({ shelf }: { shelf: AppleMusicShelf }) {
  return (
    <span className="am-list-glyph" aria-hidden>
      {shelf === 'songs' ? <NoteGlyph size={30} /> : <LibraryGlyph size={30} />}
    </span>
  )
}

/** 資料庫的「最近加入」區：失敗、載入中、空、格狀卡片四種狀態。 */
function RecentlyAdded({ failed, retry, items }: { failed: boolean; retry(): void; items: AppleMusicItem[] | null }) {
  const text = useText()
  return (
    <section className="am-section">
      <div className="am-section-head">
        <h2>{text.appleMusic.recentlyAdded}</h2>
      </div>
      {failed ? (
        <Failed onRetry={retry} />
      ) : !items ? (
        <Loading />
      ) : items.length === 0 ? (
        <p className="am-empty">{text.appleMusic.empty}</p>
      ) : (
        <div className="am-grid">
          {items.map((item, i) => (
            <Tile key={`${item.id}:${i}`} item={item} />
          ))}
        </div>
      )}
    </section>
  )
}

/**
 * 資料庫首頁：四個清單入口加「最近加入」。未登入只顯示邀請卡，
 * 狀態未明先轉圈；已登入時每次重新露面都刷新最近加入。
 */
export function Library({ shown }: { shown: boolean }) {
  const text = useText()
  const account = useAccount()
  const asked = useAsked(account === 'in' ? { ask: 'library', shelf: 'recent' } : null, useShownAgain(shown))
  const title = text.appleMusic.tabs.library
  if (account !== 'in') {
    return (
      <Scroll title={title}>
        {account === 'out' ? (
          <Pitch title={text.appleMusic.libraryPitch.title} text={text.appleMusic.libraryPitch.text} />
        ) : (
          <Loading />
        )}
      </Scroll>
    )
  }
  return (
    <Scroll title={title}>
      <div className="am-list">
        {SHELVES.map((shelf) => (
          <button
            key={shelf}
            type="button"
            className="am-list-row"
            onClick={() => openView({ kind: 'library', shelf })}
          >
            <LibraryRowGlyph shelf={shelf} />
            <span>{shelfName(text, shelf)}</span>
            <ChevronRightGlyph size={28} />
          </button>
        ))}
      </div>
      <RecentlyAdded failed={asked.failed} retry={asked.retry} items={asked.answer?.items ?? null} />
    </Scroll>
  )
}

/** 搜尋頁的「最近搜尋」一排，右上角可一次清除。 */
function RecentSearches({ recent }: { recent: AppleMusicItem[] }) {
  const text = useText()
  if (recent.length === 0) return null
  return (
    <section className="am-section">
      <div className="am-section-head">
        <h2>{text.appleMusic.recentlySearched}</h2>
        <button type="button" className="am-link" onClick={clearRecent}>
          {text.appleMusic.clear}
        </button>
      </div>
      <div className="am-shelf">
        {recent.map((item) => (
          <Tile key={item.id} item={item} />
        ))}
      </div>
    </section>
  )
}

/** 搜尋頁的分類格：每格以分類的顏色墊底，有圖就把圖壓在名字後面。 */
function BrowseCategories({
  failed,
  retry,
  categories,
}: {
  failed: boolean
  retry(): void
  categories: AppleMusicItem[] | null
}) {
  const text = useText()
  return (
    <section className="am-section">
      <div className="am-section-head">
        <h2>{text.appleMusic.browseCategories}</h2>
      </div>
      {failed ? (
        <Failed onRetry={retry} />
      ) : !categories ? (
        <Loading />
      ) : (
        <div className="am-categories">
          {categories.map((category) => (
            <button
              key={category.id}
              type="button"
              className="am-category"
              style={{ '--cover': category.color } as CSSProperties}
              onClick={() => openItem(category)}
            >
              {category.image && <img src={category.image} alt="" draggable={false} />}
              <b>{category.name}</b>
            </button>
          ))}
        </div>
      )}
    </section>
  )
}

/** 搜尋分頁自己的頁：輸入欄在頂部的列裡，這裡放最近搜尋與瀏覽分類。 */
export function Search() {
  const text = useText()
  const recent = useAppleMusic((state) => state.recent)
  const asked = useAsked({ ask: 'browse' })
  return (
    <Scroll title={text.appleMusic.tabs.search}>
      <RecentSearches recent={recent} />
      <BrowseCategories failed={asked.failed} retry={asked.retry} categories={asked.answer ?? null} />
    </Scroll>
  )
}

/**
 * 打字中的即時結果。停頓四分之一秒才真正提問，免得每打一個字就問一次；
 * 欄裡清空就回到搜尋頁本身。
 */
export function Typing({ query, onPicked }: { query: string; onPicked(): void }) {
  const [asked, setAsked] = useState(query.trim())
  useEffect(() => {
    const timer = setTimeout(() => setAsked(query.trim()), 250)
    return () => clearTimeout(timer)
  }, [query])
  if (!asked) return <Search />
  return <Results query={asked} onPicked={onPicked} />
}

/** 搜尋結果裡的一排卡，選中時先記入最近搜尋。 */
function ResultShelf({
  title,
  items,
  onPick,
}: {
  title: string
  items: AppleMusicItem[]
  onPick(item: AppleMusicItem): void
}) {
  if (items.length === 0) return null
  return (
    <section className="am-section">
      <div className="am-section-head">
        <h2>{title}</h2>
      </div>
      <div className="am-shelf">
        {items.map((item) => (
          <PickedTile key={item.id} item={item} onPick={onPick} />
        ))}
      </div>
    </section>
  )
}

/** 搜尋結果開頭的「最佳結果」：封面旁邊寫名稱與種類一行。 */
function TopResults({
  title,
  items,
  kindLine,
  onPick,
}: {
  title: string
  items: AppleMusicItem[]
  kindLine(item: AppleMusicItem): string
  onPick(item: AppleMusicItem): void
}) {
  if (items.length === 0) return null
  return (
    <section className="am-section">
      <div className="am-section-head">
        <h2>{title}</h2>
      </div>
      <div className="am-shelf am-top-results">
        {items.map((item) => (
          <button key={item.id} type="button" className="am-top-result" onClick={() => onPick(item)}>
            <Cover item={item} />
            <span className="am-song-text">
              <span className="am-song-name">
                {item.name}
                {item.explicit && <Explicit />}
              </span>
              <span className="am-song-by">{kindLine(item)}</span>
            </span>
          </button>
        ))}
      </div>
    </section>
  )
}

/**
 * 搜尋結果頁，打字即時結果與正式搜尋共用。由打字進來時選了結果要收鍵盤
 * （onPicked），正式搜尋的結果頁則沒有這回事。
 */
function Results({ query, onPicked }: { query: string; onPicked?(): void }) {
  const text = useText()
  const asked = useAsked({ ask: 'search', query })
  const kindLine = useKindLine()
  const words = text.appleMusic
  return (
    <Answered asked={asked}>
      {(results) => {
        const total =
          results.top.length +
          results.songs.length +
          results.artists.length +
          results.albums.length +
          results.playlists.length +
          results.stations.length
        if (total === 0) {
          return (
            <Scroll>
              <div className="am-none">
                <h2>{words.noResults}</h2>
                <p>{words.noResultsHint}</p>
              </div>
            </Scroll>
          )
        }
        const pick = (item: AppleMusicItem) => {
          remember(item)
          onPicked?.()
          openItem(item)
        }
        return (
          <Scroll>
            <TopResults title={words.topResults} items={results.top} kindLine={kindLine} onPick={pick} />
            {results.songs.length > 0 && (
              <Section section={{ title: words.songs, style: 'songs', items: [], songs: results.songs }} />
            )}
            <ResultShelf title={words.artists} items={results.artists} onPick={pick} />
            <ResultShelf title={words.albums} items={results.albums} onPick={pick} />
            <ResultShelf title={words.playlists} items={results.playlists} onPick={pick} />
            <ResultShelf title={words.stations} items={results.stations} onPick={pick} />
          </Scroll>
        )
      }}
    </Answered>
  )
}

/** 搜尋結果的卡，和一般卡的分別只在按下時要先記住搜尋過它。 */
function PickedTile({ item, onPick }: { item: AppleMusicItem; onPick(item: AppleMusicItem): void }) {
  const artist = item.kind === 'artist'
  return (
    <button type="button" className={artist ? 'am-tile artist' : 'am-tile'} onClick={() => onPick(item)}>
      <Cover item={item} />
      <span className="am-tile-name">{item.name}</span>
      {!artist && item.by && <span className="am-tile-by">{item.by}</span>}
    </button>
  )
}

/** 疊在分頁之上的頁，依種類分派；shown 表示它正是最頂、露面的一層。 */
export function Page({ view, shown }: { view: View; shown: boolean }) {
  switch (view.kind) {
    case 'collection':
      return <CollectionPage item={view.item} />
    case 'artist':
      return <ArtistPage item={view.item} />
    case 'curator':
      return <CuratorPage item={view.item} />
    case 'results':
      return <Results query={view.query} />
    case 'library':
      return <LibraryShelfPage shelf={view.shelf} folder={view.folder} shown={shown} />
    case 'section':
      return <SectionPage section={view.section} />
  }
}

/** 加入資料庫的圓鈕：未加入是加號，加入後變剔號並停用。 */
function AddButton({ id }: { id: string }) {
  const text = useText()
  const added = useAdded(id)
  return (
    <button
      type="button"
      className="am-round"
      aria-label={text.appleMusic.addToLibrary}
      disabled={added}
      onClick={() => addToLibrary(id, { added: text.appleMusic.added })}
    >
      {added ? <CheckGlyph size={28} /> : <PlusGlyph size={28} />}
    </button>
  )
}

/** 編輯部附註帶一點 HTML 標記，顯示前還原成純文字。 */
function plain(html: string): string {
  return html
    .replace(/<br\s*\/?>/gi, '\n')
    .replace(/<[^>]+>/g, '')
    .replace(/&amp;/g, '&')
    .replace(/&quot;/g, '"')
    .replace(/&#39;/g, '’')
}

/**
 * 專輯或歌單頁的頭部：封面在左，名稱、出處、類別與年份、播放按鈕在右。
 * 資料未到時先用卡片本身帶的名稱與封面，到了再換成完整資料；
 * 專輯的藝人名可按，跳去藝人頁。
 */
function CollectionHead({
  shown,
  album,
  artistId,
  meta,
  description,
  trackCount,
  tracks,
}: {
  shown: AppleMusicItem
  album: boolean
  artistId: string | undefined
  meta: string | null
  description: string | undefined
  trackCount: number
  tracks: AppleMusicTrack[]
}) {
  const text = useText()
  const words = text.appleMusic
  return (
    <header className="am-collection-head">
      <Cover item={shown} className="am-collection-cover" />
      <div className="am-collection-text">
        <h1>
          {shown.name}
          {shown.explicit && <Explicit />}
        </h1>
        {shown.by && (
          <p className="am-collection-by">
            {album && artistId ? (
              <button type="button" onClick={() => openArtist(artistId, shown.by)}>
                {shown.by}
              </button>
            ) : (
              shown.by
            )}
          </p>
        )}
        {meta && <p className="am-collection-meta">{meta}</p>}
        <div className="am-actions">
          <PlayButtons
            playLabel={words.play}
            shuffleLabel={words.shuffle}
            disabled={trackCount === 0}
            onPlay={() => playFrom(shown, tracks, null, false)}
            onShuffle={() => playFrom(shown, tracks, null, true)}
          />
          <AddButton id={shown.id} />
        </div>
        {description && <p className="am-collection-note">{plain(description)}</p>}
      </div>
    </header>
  )
}

/**
 * 專輯或歌單頁。專輯的歌以編號排，客串歌手寫在行尾；
 * 歌單的歌以封面排，每行寫歌手。底部一行總結首數與總長度。
 */
function CollectionPage({ item }: { item: AppleMusicItem }) {
  const text = useText()
  const asked = useAsked({ ask: 'collection', id: item.id })
  const page = asked.answer
  const shown = page?.item ?? item
  const tracks = page?.tracks ?? []
  const album = shown.kind === 'album'
  const length = tracks.reduce((sum, track) => sum + track.duration, 0)
  const words = text.appleMusic
  const meta = page && (page.genre || page.year) ? [page.genre, page.year].filter(Boolean).join(' · ') : undefined
  return (
    <div className="am-scroll" style={{ '--cover': shown.color } as CSSProperties}>
      <CollectionHead
        shown={shown}
        album={album}
        artistId={page?.tracks[0]?.artistId ?? undefined}
        meta={meta || null}
        description={page?.description ?? undefined}
        trackCount={tracks.length}
        tracks={tracks}
      />
      {asked.failed && <Failed onRetry={asked.retry} />}
      {!page && !asked.failed && <Loading />}
      {page && (
        <>
          <div className="am-songs">
            {tracks.map((track, i) => (
              <SongRow
                key={`${track.id}:${i}`}
                track={track}
                contextId={shown.id}
                cover={!album}
                number={album ? (track.number ?? i + 1) : null}
                onPlay={() => playFrom(shown, tracks, i)}
                end={
                  !album ? null : track.artist !== shown.by ? (
                    <span className="am-song-aside">{track.artist}</span>
                  ) : null
                }
              />
            ))}
          </div>
          {tracks.length > 0 && <p className="am-foot">{words.length(tracks.length, length)}</p>}
        </>
      )}
    </div>
  )
}

/**
 * 藝人頁：大圖橫跨頂部，播放圓鈕與名字壓在圖上；
 * 下面先是熱門歌曲，再是專輯等其他區塊。播放鈕播的是熱門歌曲清單。
 */
function ArtistPage({ item }: { item: AppleMusicItem }) {
  const text = useText()
  const asked = useAsked({ ask: 'artist', id: item.id })
  const page = asked.answer
  const shown = page?.item ?? item
  const picture = shown.wide ?? shown.image
  const canPlay = !!page && page.top.length > 0
  return (
    <div className="am-scroll am-artist" style={{ '--cover': shown.color } as CSSProperties}>
      <header className="am-artist-head">
        {picture && <img src={picture} alt="" draggable={false} />}
        <div className="am-artist-name">
          <button
            type="button"
            className="am-play-round"
            aria-label={text.appleMusic.play}
            disabled={!canPlay}
            onClick={() => page && playFrom(shown, page.top, null, false)}
          >
            <PlayGlyph size={34} />
          </button>
          <h1>{shown.name}</h1>
        </div>
      </header>
      {asked.failed && <Failed onRetry={asked.retry} />}
      {!page && !asked.failed && <Loading />}
      {page && (
        <>
          {page.top.length > 0 && (
            <Section section={{ title: text.appleMusic.topSongs, style: 'songs', items: [], songs: page.top }} />
          )}
          {page.sections.map((section, i) => (
            <Section key={`${section.title}:${i}`} section={section} />
          ))}
        </>
      )}
    </div>
  )
}

/** 分類頁：標題用分類名，內容是編輯部為該分類排的區塊。 */
function CuratorPage({ item }: { item: AppleMusicItem }) {
  const asked = useAsked({ ask: 'curator', id: item.id })
  return (
    <Answered asked={asked} title={item.name}>
      {(page) => (
        <Scroll title={item.name}>
          <Sections sections={page.sections} />
        </Scroll>
      )}
    </Answered>
  )
}

/** 某區塊的「查看全部」：有歌就列歌，否則卡片排成格。 */
function SectionPage({ section }: { section: AppleMusicSection }) {
  return (
    <Scroll title={section.title}>
      {section.songs.length > 0 ? (
        <div className="am-songs">
          {section.songs.map((track, i) => (
            <SongRow key={`${track.id}:${i}`} track={track} cover onPlay={() => playFrom(null, section.songs, i)} />
          ))}
        </div>
      ) : (
        <div className="am-grid">
          {section.items.map((item, i) => (
            <Tile key={`${item.id}:${i}`} item={item} />
          ))}
        </div>
      )}
    </Scroll>
  )
}

/** 篩選選單裡「全部」那一項的名稱，依清單種類而定。 */
function allOf(text: Text, shelf: AppleMusicShelf): string {
  const all = text.appleMusic.all
  return shelf === 'albums' ? all.albums : shelf === 'songs' ? all.songs : all.playlists
}

/** 哪些清單可以只看我的最愛（Apple Music 只為歌單、專輯、歌曲評分）。 */
const FAVOURABLE: AppleMusicShelf[] = ['playlists', 'albums', 'songs']

/**
 * 資料庫的一個清單頁。標題右邊是篩選與「更多」兩個控制（格狀或列表、排序），
 * 下面有即時搜尋欄，再下面才是清單本身。
 * 排序交給 Apple Music 做；換排序時先留著舊清單，等新答案到才換，避免閃爍。
 * 篩選最愛與欄內搜尋則在本地即時完成。
 */
function LibraryShelfPage({
  shelf,
  folder,
  shown,
}: {
  shelf: AppleMusicShelf
  folder?: AppleMusicItem
  shown: boolean
}) {
  const text = useText()
  const look = useAppleMusic((state) => state.libraryLooks[shelf])
  const asked = useAsked(
    {
      ask: 'library',
      shelf,
      ...(look.sort ? { sort: look.sort } : {}),
      ...(folder ? { folder: folder.id } : {}),
      language: text.locale,
    },
    useShownAgain(shown),
  )
  // 記住上一份答案：新排序的答案未到之前，畫面繼續顯示舊的那份。
  const [kept, setKept] = useState(asked.answer)
  if (asked.answer && asked.answer !== kept) setKept(asked.answer)
  const found = asked.answer ?? kept
  const [query, setQuery] = useState('')
  const title = folder?.name ?? shelfName(text, shelf)
  const wanted = query.trim().toLocaleLowerCase()
  const matches = (name: string, by: string) =>
    !wanted || name.toLocaleLowerCase().includes(wanted) || by.toLocaleLowerCase().includes(wanted)
  const favouritesOnly = look.filter === 'favorites'
  const items = (found?.items ?? []).filter((item) => (!favouritesOnly || item.favorite) && matches(item.name, item.by))
  const songs = (found?.songs ?? []).filter(
    (song) => (!favouritesOnly || song.favorite) && matches(song.name, song.artist),
  )
  return (
    <Scroll>
      <div className="am-page-head">
        <h1 className="am-title">{title}</h1>
        <LibraryControls shelf={shelf} look={look} sorts={found?.sorts ?? []} sort={found?.sort ?? null} />
      </div>
      <div className="am-find">
        <TextField
          id={`apple-music-library-${shelf}`}
          value={query}
          onChange={setQuery}
          hint={text.appleMusic.find}
          label={text.appleMusic.find}
          icon={<SearchGlyph size={28} />}
        />
      </div>
      {asked.failed && !found && <Failed onRetry={asked.retry} />}
      {!found && !asked.failed && <Loading />}
      {found && items.length + songs.length === 0 && <p className="am-empty">{text.appleMusic.empty}</p>}
      {songs.length > 0 && <SongList songs={songs} />}
      {items.length > 0 &&
        (look.view === 'grid' ? (
          <div className="am-grid">
            {items.map((item, i) => (
              <Tile key={`${item.id}:${i}`} item={item} />
            ))}
          </div>
        ) : (
          <div className="am-list">
            {items.map((item, i) => (
              <ListRow key={`${item.id}:${i}`} item={item} />
            ))}
          </div>
        ))}
    </Scroll>
  )
}

/** 資料庫列表的一行：最愛的星號在邊欄，封面、名稱（專輯加藝人），右邊箭嘴。 */
function ListRow({ item }: { item: AppleMusicItem }) {
  return (
    <button type="button" className="am-list-item" onClick={() => openItem(item)}>
      <span className="am-list-star" aria-hidden>
        {item.favorite && <StarGlyph size={18} on />}
      </span>
      <Cover item={item} />
      <span className="am-song-text">
        <span className="am-list-name">{item.name}</span>
        {item.kind === 'album' && item.by && <span className="am-song-by">{item.by}</span>}
      </span>
      <ChevronRightGlyph size={28} />
    </button>
  )
}

/** 彈出選單在 app 內的位置：貼在控制鈕下方，右邊與控制鈕對齊（app 自己的像素）。 */
type MenuPlace = { app: HTMLElement; top: number; right: number }

/**
 * 量出彈出選單該放的位置。選單畫在 app 層而不是頁面的捲動區裡：
 * 玻璃效果在捲動區內會令底下的文字與細線穿透變銳，畫在外面才乾淨，
 * 而且遮罩能防止頁面在選單打開時捲走。
 */
function useMenuPlace(menu: 'filter' | 'more' | null, controls: { current: HTMLDivElement | null }) {
  const [place, setPlace] = useState<MenuPlace | null>(null)
  useLayoutEffect(() => {
    const app = controls.current?.closest<HTMLElement>('.am-app')
    if (!menu || !app || !controls.current) return
    const outer = app.getBoundingClientRect()
    const inner = controls.current.getBoundingClientRect()
    // 駕駛室可能把整個 app 縮放顯示，換算回 app 自己的像素。
    const scale = outer.width / app.offsetWidth || 1
    setPlace({ app, top: (inner.bottom - outer.top) / scale + 10, right: (outer.right - inner.right) / scale })
  }, [menu, controls])
  return place
}

/** 篩選選單：全部，或只看我的最愛。 */
function FilterMenu({
  shelf,
  filtering,
  place,
  onChoose,
}: {
  shelf: AppleMusicShelf
  filtering: boolean
  place: MenuPlace
  onChoose(change: Partial<LibraryLook>): void
}) {
  const text = useText()
  const words = text.appleMusic
  return (
    <div className="am-popover glass" role="menu" style={{ top: place.top, right: place.right }}>
      <MenuItem on={!filtering} glyph={<AllGlyph size={28} />} onPick={() => onChoose({ filter: 'all' })}>
        {allOf(text, shelf)}
      </MenuItem>
      <hr />
      <MenuItem on={filtering} glyph={<StarGlyph size={28} />} onPick={() => onChoose({ filter: 'favorites' })}>
        {words.favorites}
      </MenuItem>
    </div>
  )
}

/** 「更多」選單：格狀或列表（歌曲清單沒有這一項），以及 Apple Music 給的排序方式。 */
function MoreMenu({
  look,
  views,
  sorts,
  sort,
  place,
  onChoose,
}: {
  look: LibraryLook
  views: boolean
  sorts: { id: string; label: string }[]
  sort: string | null
  place: MenuPlace
  onChoose(change: Partial<LibraryLook>): void
}) {
  const text = useText()
  const words = text.appleMusic
  return (
    <div className="am-popover glass" role="menu" style={{ top: place.top, right: place.right }}>
      {views && (
        <>
          <MenuItem on={look.view === 'grid'} glyph={<GridGlyph size={28} />} onPick={() => onChoose({ view: 'grid' })}>
            {words.grid}
          </MenuItem>
          <MenuItem on={look.view === 'list'} glyph={<ListGlyph size={28} />} onPick={() => onChoose({ view: 'list' })}>
            {words.list}
          </MenuItem>
        </>
      )}
      {views && sorts.length > 0 && <hr />}
      {sorts.map((each) => (
        <MenuItem key={each.id} on={each.id === sort} onPick={() => onChoose({ sort: each.id })}>
          {each.label || words.sorts[each.id as keyof typeof words.sorts] || each.id}
        </MenuItem>
      ))}
    </div>
  )
}

/**
 * 清單頁右上角的控制膠囊：篩選鈕（篩選中時亮起）與「更多」鈕，
 * 各自在下方打開選單；選了任何一項就套用並收起選單。
 */
function LibraryControls({
  shelf,
  look,
  sorts,
  sort,
}: {
  shelf: AppleMusicShelf
  look: LibraryLook
  sorts: { id: string; label: string }[]
  sort: string | null
}) {
  const text = useText()
  const [menu, setMenu] = useState<'filter' | 'more' | null>(null)
  const controls = useRef<HTMLDivElement>(null)
  const place = useMenuPlace(menu, controls)
  const words = text.appleMusic
  const filtering = look.filter !== 'all'
  const choose = (change: Partial<LibraryLook>) => {
    setLibraryLook(shelf, change)
    setMenu(null)
  }
  const views = shelf !== 'songs'
  const toggle = (which: 'filter' | 'more') => setMenu(menu === which ? null : which)
  return (
    <div className="am-controls" ref={controls}>
      <div className="am-control-bar glass">
        {FAVOURABLE.includes(shelf) && (
          <button
            type="button"
            className={filtering ? 'am-control on' : 'am-control'}
            aria-label={words.filter}
            aria-expanded={menu === 'filter'}
            onClick={() => toggle('filter')}
          >
            <FilterGlyph size={30} />
          </button>
        )}
        {(views || sorts.length > 0) && (
          <button
            type="button"
            className="am-control"
            aria-label={words.more}
            aria-expanded={menu === 'more'}
            onClick={() => toggle('more')}
          >
            <MoreGlyph size={30} />
          </button>
        )}
      </div>
      {menu &&
        place &&
        createPortal(
          <>
            <div className="am-menu-veil" onClick={() => setMenu(null)} />
            {menu === 'filter' ? (
              <FilterMenu shelf={shelf} filtering={filtering} place={place} onChoose={choose} />
            ) : (
              <MoreMenu look={look} views={views} sorts={sorts} sort={sort} place={place} onChoose={choose} />
            )}
          </>,
          place.app,
        )}
    </div>
  )
}

/** 選單裡的一項：選中時左邊有剔號，可帶圖示，右邊是文字。 */
function MenuItem({
  on,
  glyph,
  onPick,
  children,
}: {
  on: boolean
  glyph?: ReactNode
  onPick(): void
  children: ReactNode
}) {
  return (
    <button type="button" role="menuitemradio" aria-checked={on} className="am-menu-item" onClick={onPick}>
      <span className="am-menu-check">{on && <CheckGlyph size={24} />}</span>
      {glyph && <span className="am-menu-glyph">{glyph}</span>}
      <span>{children}</span>
    </button>
  )
}

/** 資料庫的歌曲清單：頂部播放與隨機播放，下面逐首列出。 */
function SongList({ songs }: { songs: AppleMusicTrack[] }) {
  const text = useText()
  return (
    <>
      <div className="am-actions">
        <PlayButtons
          playLabel={text.appleMusic.play}
          shuffleLabel={text.appleMusic.shuffle}
          onPlay={() => playFrom(null, songs, null, false)}
          onShuffle={() => playFrom(null, songs, null, true)}
        />
      </div>
      <div className="am-songs">
        {songs.map((track, i) => (
          <SongRow key={`${track.id}:${i}`} track={track} cover onPlay={() => playFrom(null, songs, i)} />
        ))}
      </div>
    </>
  )
}
