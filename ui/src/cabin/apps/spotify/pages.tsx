// Spotify 的各個內容頁：首頁、瀏覽與搜尋、你的音樂庫，以及歌單／專輯／藝人頁。
// 資料一律經 spotify.ts 向 host 提問（ask 物件的形狀即 host 指令，不可隨意更改）；
// 本檔只決定頁面如何組織與呈現，class 名稱與語言鍵維持不變，視覺由 spotify.css 控制。
import { type CSSProperties, type UIEvent, useEffect, useState } from 'react'
import { useText } from '../../state/text'
import { useMore } from '../more'
import {
  AddGlyph,
  CloseGlyph,
  Equalizer,
  GridGlyph,
  ListGlyph,
  PauseGlyph,
  PlayGlyph,
  ShuffleGlyph,
  SortGlyph,
  VerifiedGlyph,
} from './glyphs'
import { type Kept, readKept } from './kept'
import { type Covered, trackCover, useKindLine, usePlaysFrom } from './look'
import {
  BrowseSkeleton,
  Card,
  Chips,
  Cover,
  ItemRow,
  PageSkeleton,
  RowsSkeleton,
  Shelf,
  ShelfSkeleton,
  ShortcutsSkeleton,
  TrackRow,
} from './parts'
import {
  ask,
  createPlaylist,
  forget,
  openItem,
  openView,
  playFrom,
  playOrPause,
  remember,
  type SpotifyItem,
  type SpotifyResults,
  type SpotifyTrack,
  type Tab,
  toggleSaved,
  toggleShuffle,
  useAccount,
  useAnswer,
  useAsked,
  useSaved,
  useSpotify,
  type View,
} from './spotify'

/* ------------------------------------------------------------ 共用小件 */

/** Spotify 沒有回應時的錯誤區塊，附「再試一次」。 */
function Failed({ onRetry }: { onRetry(): void }) {
  const text = useText()
  return (
    <div className="sp-failed">
      <h2>{text.spotify.failed}</h2>
      <button type="button" className="sp-pill white small" onClick={onRetry}>
        {text.spotify.tryAgain}
      </button>
    </div>
  )
}

/** 整頁失敗（堆疊頁專用，錯誤區塊置於可捲動頁面內）。 */
function FailedPage({ onRetry }: { onRetry(): void }) {
  return (
    <div className="sp-scroll sp-nothing">
      <Failed onRetry={onRetry} />
    </div>
  )
}

/** 堆疊在分頁之上的頁面，按種類分派。 */
export function Page({ view }: { view: View }) {
  switch (view.kind) {
    case 'collection':
      return <CollectionPage uri={view.uri} />
    case 'artist':
      return <ArtistPage uri={view.uri} />
    case 'results':
      return <Results query={view.query} />
    case 'shelf':
      return <ShelfPage title={view.title} items={view.items} />
  }
}

/** 「顯示全部」頁：把一列橫架的卡片攤成格狀。 */
function ShelfPage({ title, items }: { title: string; items: SpotifyItem[] }) {
  return (
    <div className="sp-scroll">
      <h2 className="sp-page-title">{title}</h2>
      <div className="sp-grid">
        {items.map((item) => (
          <Card key={item.uri} item={item} onOpen={openItem} />
        ))}
      </div>
    </div>
  )
}

/* ------------------------------------------------------------ 頂部色暈 */

// 正在播放歌曲的封面色；沒有播放時用呼叫端給的後備色。
function usePlayingColor(fallback: string | undefined): string | undefined {
  return useSpotify((state) => {
    const playback = state.playback
    return playback ? playback.tracks[playback.index]?.color : fallback
  })
}

/**
 * 應用頂部的色暈（連頂欄背後一併染上）：首頁用播放中歌曲的顏色（未播放時用首頁第一組內容的顏色），
 * 歌單／專輯／藝人頁用該頁封面的顏色，令頂欄與頁面融為一體；其餘情況與輸入期間不顯示。
 */
export function Wash({ tab, typing }: { tab: Tab; typing: boolean }) {
  const account = useAccount()
  const top = useSpotify((state) => state.views[tab].at(-1))
  const home = useAnswer(account === 'unknown' ? null : { ask: 'home', facet: '', signedIn: account === 'in' })
  const homeColor = usePlayingColor(home?.shortcuts[1]?.color ?? home?.sections[0]?.items[0]?.color)
  const collection = useAnswer(top?.kind === 'collection' ? { ask: 'collection', uri: top.uri } : null)
  const artist = useAnswer(top?.kind === 'artist' ? { ask: 'artist', uri: top.uri } : null)

  const pageColor =
    top?.kind === 'collection' ? collection?.item.color : top?.kind === 'artist' ? artist?.item.color : undefined
  const mode = typing ? null : pageColor ? 'page' : tab === 'home' && !top ? 'home' : null
  const color = mode === 'page' ? pageColor : mode === 'home' ? homeColor : undefined
  return (
    <div
      className={mode ? `sp-wash ${mode}` : 'sp-wash away'}
      style={{ '--wash': color ?? 'transparent' } as CSSProperties}
    />
  )
}

/* ---------------------------------------------------------------- 首頁 */

/** 首頁頂部的一格捷徑：封面加名稱；正是播放來源時名稱亮起並顯示律動條。 */
function Shortcut({ item }: { item: SpotifyItem }) {
  const { from, playing } = usePlaysFrom(item.uri)
  return (
    <button type="button" className="sp-shortcut" onClick={() => openItem(item)}>
      <Cover item={item} />
      <span className={from ? 'sp-shortcut-name sp-on' : 'sp-shortcut-name'}>{item.name}</span>
      {from && (
        <span className="sp-shortcut-eq">
          <Equalizer playing={playing} />
        </span>
      )}
    </button>
  )
}

function ShortcutGrid({ items }: { items: SpotifyItem[] }) {
  return (
    <div className="sp-shortcuts">
      {items.map((item) => (
        <Shortcut key={item.uri} item={item} />
      ))}
    </div>
  )
}

/**
 * 首頁：篩選膠囊、八格捷徑、Spotify 挑選的各列橫架。
 *
 * 帳戶狀態未明時不提問，避免先閃出錯誤版本的首頁；未登入時顯示公開首頁且不帶篩選。
 * 每次開啟、以及其他來源開始播放後不久（played 計數變化）都會重新提問，
 * 令「最近播放」跟得上。等待回應期間，先顯示上次保留的捷徑與最近播放（見 kept.ts）。
 */
export function Home() {
  const text = useText()
  const account = useAccount()
  const signedIn = account === 'in'
  const [facet, setFacet] = useState('')
  const played = useSpotify((state) => state.played)
  const [kept] = useState(readKept)

  const asked = useAsked(account === 'unknown' ? null : { ask: 'home', facet: signedIn ? facet : '', signedIn }, played)
  const home = asked.answer
  // 篩選膠囊取自未篩選的首頁回應，因為篩選後的回應未必重複附上膠囊清單。
  const all = useAnswer(account === 'unknown' ? null : { ask: 'home', facet: '', signedIn })
  const chips = signedIn ? (all?.chips ?? []) : []
  const showKept = !home && !facet && account !== 'out'

  return (
    <div className="sp-scroll sp-home">
      {chips.length > 0 && (
        <Chips
          options={[{ id: '', label: text.spotify.filters.all }, ...chips]}
          chosen={facet}
          onChoose={(id) => setFacet(facet === id ? '' : id)}
        />
      )}
      {asked.failed && <Failed onRetry={asked.retry} />}
      {!home && !asked.failed && <HomeWaiting kept={kept} showKept={showKept} />}
      {home && <HomeContent shortcuts={home.shortcuts} sections={home.sections} />}
    </div>
  )
}

/** 首頁等待回應時：有保留資料先顯示保留的捷徑與最近播放，其餘以骨架屏佔位。 */
function HomeWaiting({ kept, showKept }: { kept: Kept; showKept: boolean }) {
  return (
    <>
      {showKept && kept.shortcuts.length > 0 ? <ShortcutGrid items={kept.shortcuts} /> : <ShortcutsSkeleton />}
      {showKept && kept.recent && kept.recent.items.length > 0 && (
        <Shelf title={kept.recent.title} items={kept.recent.items} onOpen={openItem} />
      )}
      <ShelfSkeleton />
      <ShelfSkeleton />
    </>
  )
}

/** 首頁正式內容：頭八格捷徑，加上各列橫架（多於五項的橫架附「顯示全部」）。 */
function HomeContent({
  shortcuts,
  sections,
}: {
  shortcuts: SpotifyItem[]
  sections: { title: string; items: SpotifyItem[] }[]
}) {
  const text = useText()
  return (
    <>
      {shortcuts.length > 0 && <ShortcutGrid items={shortcuts.slice(0, 8)} />}
      {/* 多列橫架可能同名（例如「為你而設」），key 須連同位置一併區分。 */}
      {sections.map((section, index) => (
        <Shelf
          key={`${index}:${section.title}`}
          title={section.title}
          items={section.items}
          onOpen={openItem}
          action={
            section.items.length > 5 && (
              <button
                type="button"
                className="sp-show-all"
                onClick={() => openView({ kind: 'shelf', title: section.title, items: section.items })}
              >
                {text.spotify.showAll}
              </button>
            )
          }
        />
      ))}
    </>
  )
}

/* ---------------------------------------------------------- 瀏覽與搜尋 */

// 分類磚名稱逐詞不斷行（避免連字號處被拆開）；斜線後容許換行，以零寬空格標記。
function tileWords(name: string) {
  return name.split(' ').map((word, i) => (
    <span key={i}>
      {i > 0 && ' '}
      {word.split('/').map((part, j, parts) => (
        <span key={j}>
          <span className="sp-tile-word">{j < parts.length - 1 ? `${part}/` : part}</span>
          {j < parts.length - 1 && '​'}
        </span>
      ))}
    </span>
  ))
}

/** 搜尋分頁的根頁：「瀏覽全部」彩色分類磚，按下即以分類名搜尋。 */
export function Browse({ onSearch }: { onSearch(query: string): void }) {
  const text = useText()
  const asked = useAsked({ ask: 'browse' })
  const categories = asked.answer
  return (
    <div className="sp-scroll">
      <h2 className="sp-page-title">{text.spotify.browseAll}</h2>
      {asked.failed && <Failed onRetry={asked.retry} />}
      {!categories && !asked.failed && <BrowseSkeleton />}
      <div className="sp-browse">
        {categories?.map((category) => (
          <CategoryTile
            key={category.name}
            name={category.name}
            color={category.color}
            cover={category.cover}
            onSearch={onSearch}
          />
        ))}
      </div>
    </div>
  )
}

/** 一塊分類磚：分類色底、名稱，封面斜靠右下角（由樣式表定位）。 */
function CategoryTile({
  name,
  color,
  cover,
  onSearch,
}: {
  name: string
  color: string
  cover: Covered | null | undefined
  onSearch(query: string): void
}) {
  return (
    <button type="button" className="sp-tile" style={{ background: color }} onClick={() => onSearch(name)}>
      <span className="sp-tile-name">{tileWords(name)}</span>
      {cover && <Cover item={cover} className="sp-tile-cover" />}
    </button>
  )
}

/** 搜尋到的一首歌：按下即播放，並以其專輯為播放來源、其餘搜尋到的歌曲排在其後。 */
function SongRow({
  track,
  others,
  onPlayed,
}: {
  track: SpotifyTrack
  others: SpotifyTrack[]
  onPlayed?(): void
}) {
  const text = useText()
  const playing = useSpotify((state) => state.playback?.tracks[state.playback.index]?.uri === track.uri)
  const play = () => {
    const album: SpotifyItem = {
      uri: track.album.uri,
      kind: 'album',
      name: track.album.name,
      by: track.artists[0]?.name ?? '',
      description: '',
      image: track.image,
      color: track.color,
    }
    // 由所按歌曲開始，其餘歌曲接在其後並繞回開頭，令佇列完整。
    const from = others.indexOf(track)
    playFrom(album, from >= 0 ? [...others.slice(from), ...others.slice(0, from)] : [track], 0)
    onPlayed?.()
  }
  return (
    <div className="sp-row">
      <button type="button" className="sp-row-open" onClick={play}>
        <Cover item={trackCover(track)} />
        <span className="sp-row-text">
          <span className={playing ? 'sp-row-name sp-on' : 'sp-row-name'}>{track.name}</span>
          <span className="sp-row-sub">
            {track.explicit && <span className="sp-explicit">{text.spotify.explicit}</span>}
            <span>
              {text.spotify.kinds.song} • {track.artists.map((a) => a.name).join(', ')}
            </span>
          </span>
        </span>
      </button>
    </div>
  )
}

/** 未輸入任何字時的輸入層：最近搜尋紀錄，可逐項移除或全部清除。 */
function RecentSearches({ onOpen }: { onOpen(item: SpotifyItem): void }) {
  const text = useText()
  const recent = useSpotify((state) => state.recent)
  return (
    <div className="sp-scroll">
      {recent.length > 0 && <h2 className="sp-page-title small">{text.spotify.recentSearches}</h2>}
      <div className="sp-rows">
        {recent.map((item) => (
          <ItemRow
            key={item.uri}
            item={item}
            onOpen={onOpen}
            end={
              <button
                type="button"
                className="sp-row-end"
                aria-label={text.spotify.forget}
                onClick={() => forget(item.uri)}
              >
                <CloseGlyph />
              </button>
            }
          />
        ))}
      </div>
      {recent.length > 0 && (
        <button
          type="button"
          className="sp-pill outline small sp-clear-recent"
          onClick={() => useSpotify.setState({ recent: [] })}
        >
          {text.spotify.clearRecent}
        </button>
      )}
    </div>
  )
}

/**
 * 輸入期間的即時結果層。停頓 200 毫秒才提問，避免逐字打擾 host；
 * 尚未輸入時改顯示最近搜尋。選取任何項目都會記入最近搜尋並收起鍵盤。
 */
export function Typing({ query, onPicked }: { query: string; onPicked(): void }) {
  const [asked, setAsked] = useState(query.trim())
  useEffect(() => {
    const timer = setTimeout(() => setAsked(query.trim()), 200)
    return () => clearTimeout(timer)
  }, [query])
  const results = useAnswer(asked ? { ask: 'search', query: asked } : null)

  const open = (item: SpotifyItem) => {
    remember(item)
    onPicked()
    openItem(item)
  }

  if (!query.trim()) return <RecentSearches onOpen={open} />
  if (!results) return null

  // 次序：最佳結果、頭三首歌曲，其後藝人／歌單／專輯各取兩項（最佳結果不重複出現）。
  const rest = [
    ...results.artists.filter((a) => a.uri !== results.top?.uri).slice(0, 2),
    ...results.playlists.filter((p) => p.uri !== results.top?.uri).slice(0, 2),
    ...results.albums.slice(0, 2),
  ]
  return (
    <div className="sp-scroll">
      <div className="sp-rows">
        {results.top && <ItemRow item={results.top} onOpen={open} />}
        {results.tracks.slice(0, 3).map((track) => (
          <SongRow key={track.uri} track={track} others={results.tracks} onPlayed={onPicked} />
        ))}
        {rest.map((item) => (
          <ItemRow key={item.uri} item={item} onOpen={open} />
        ))}
      </div>
    </div>
  )
}

type ResultsFilter = 'all' | 'songs' | 'artists' | 'playlists' | 'albums'

/** 最佳結果大卡：可能是藝人／歌單／專輯，也可能只是一首歌（按下即播放）。 */
function TopResult({ results, onOpen }: { results: SpotifyResults; onOpen(item: SpotifyItem): void }) {
  const text = useText()
  const kindLine = useKindLine()
  const { top, topTrack } = results
  if (top) {
    return (
      <button type="button" className="sp-top-result" onClick={() => onOpen(top)}>
        <Cover item={top} />
        <span className="sp-top-name">{top.name}</span>
        <span className="sp-top-kind">{kindLine(top)}</span>
      </button>
    )
  }
  if (!topTrack) return null
  const playTopTrack = () =>
    playFrom(
      {
        uri: topTrack.album.uri,
        kind: 'album',
        name: topTrack.album.name,
        by: '',
        description: '',
        image: topTrack.image,
        color: topTrack.color,
      },
      results.tracks,
      0,
    )
  return (
    <button type="button" className="sp-top-result" onClick={playTopTrack}>
      <Cover item={trackCover(topTrack)} />
      <span className="sp-top-name">{topTrack.name}</span>
      <span className="sp-top-kind">
        {text.spotify.kinds.song} • {topTrack.artists.map((a) => a.name).join(', ')}
      </span>
    </button>
  )
}

/** 搜尋結果頁：「全部」時最佳結果與歌曲並排、其餘種類各成橫架；選定種類時只顯示該種類。 */
function Results({ query }: { query: string }) {
  const text = useText()
  const asked = useAsked({ ask: 'search', query })
  const results = asked.answer
  const [filter, setFilter] = useState<ResultsFilter>('all')

  if (asked.failed) return <FailedPage onRetry={asked.retry} />
  if (!results) {
    return (
      <div className="sp-scroll">
        <RowsSkeleton />
      </div>
    )
  }
  const nothingFound =
    !results.top &&
    !results.topTrack &&
    results.tracks.length + results.artists.length + results.playlists.length + results.albums.length === 0
  if (nothingFound) {
    return (
      <div className="sp-scroll sp-nothing">
        <h2>{text.spotify.noResults(query)}</h2>
        <p>{text.spotify.noResultsHint}</p>
      </div>
    )
  }

  const open = (item: SpotifyItem) => {
    remember(item)
    openItem(item)
  }
  const options: { id: ResultsFilter; label: string }[] = [
    { id: 'all', label: text.spotify.filters.all },
    { id: 'songs', label: text.spotify.songs },
    { id: 'artists', label: text.spotify.artists },
    { id: 'playlists', label: text.spotify.playlists },
    { id: 'albums', label: text.spotify.albums },
  ]
  return (
    <div className="sp-scroll">
      <Chips options={options} chosen={filter} onChoose={(id) => setFilter(filter === id ? 'all' : id)} />
      {filter === 'all' && (
        <>
          <div className="sp-top-results">
            <section className="sp-section">
              <div className="sp-section-head">
                <h3>{text.spotify.topResult}</h3>
              </div>
              <TopResult results={results} onOpen={open} />
            </section>
            {results.tracks.length > 0 && (
              <section className="sp-section sp-top-songs">
                <div className="sp-section-head">
                  <h3>{text.spotify.songs}</h3>
                </div>
                <div className="sp-rows">
                  {results.tracks.slice(0, 4).map((track) => (
                    <SongRow key={track.uri} track={track} others={results.tracks} />
                  ))}
                </div>
              </section>
            )}
          </div>
          {[
            { title: text.spotify.artists, items: results.artists },
            { title: text.spotify.playlists, items: results.playlists },
            { title: text.spotify.albums, items: results.albums },
          ].map((shelf) => (
            <Shelf key={shelf.title} title={shelf.title} items={shelf.items} onOpen={open} />
          ))}
        </>
      )}
      {filter === 'songs' && (
        <div className="sp-rows">
          {results.tracks.map((track) => (
            <SongRow key={track.uri} track={track} others={results.tracks} />
          ))}
        </div>
      )}
      {(filter === 'artists' || filter === 'playlists' || filter === 'albums') && (
        <div className="sp-grid">
          {results[filter].map((item) => (
            <Card key={item.uri} item={item} onOpen={open} />
          ))}
        </div>
      )}
    </div>
  )
}

/* ------------------------------------------------------------ 你的音樂庫 */

/** 音樂庫根頁：帳戶未明時先顯示骨架；已登入顯示自己的收藏，未登入顯示入門步驟。 */
export function Library() {
  const account = useAccount()
  if (account === 'unknown') {
    return (
      <div className="sp-scroll">
        <RowsSkeleton />
      </div>
    )
  }
  return account === 'in' ? <OwnLibrary /> : <FirstSteps />
}

/** 未登入的音樂庫：建立第一個歌單（會要求登入），或去瀏覽 Podcast。 */
function FirstSteps() {
  const text = useText()
  const browsePodcasts = () => {
    useSpotify.setState({ tab: 'search' })
    openView({ kind: 'results', query: text.spotify.filters.podcasts })
  }
  const steps = [
    { words: text.spotify.firstPlaylist, action: createPlaylist },
    { words: text.spotify.firstPodcasts, action: browsePodcasts },
  ] as const
  return (
    <div className="sp-scroll">
      <h2 className="sp-page-title">{text.spotify.library}</h2>
      <div className="sp-first-steps">
        {steps.map(({ words, action }) => (
          <section key={words.title} className="sp-first-step">
            <h3>{words.title}</h3>
            <p>{words.text}</p>
            <button type="button" className="sp-pill white small" onClick={action}>
              {words.button}
            </button>
          </section>
        ))}
      </div>
    </div>
  )
}

type LibraryFilter = 'playlist' | 'artist' | 'album' | 'show'

/**
 * 已登入的音樂庫：種類篩選（選中後只剩該膠囊，旁邊有交叉可清除）、
 * 「最近」排序標示、列表／格狀切換。等待回應時先顯示上次保留的清單。
 * 「已按讚的歌曲」歸入歌單篩選之下。
 */
function OwnLibrary() {
  const text = useText()
  const asked = useAsked({ ask: 'library' }, 0)
  const [kept] = useState(readKept)
  const items = asked.answer ?? kept.library
  const [filter, setFilter] = useState<LibraryFilter | null>(null)
  const [grid, setGrid] = useState(false)

  const shown = (items ?? []).filter(
    (item) => !filter || item.kind === filter || (filter === 'playlist' && item.kind === 'liked'),
  )
  const options: { id: LibraryFilter; label: string }[] = [
    { id: 'playlist', label: text.spotify.playlists },
    { id: 'artist', label: text.spotify.artists },
    { id: 'album', label: text.spotify.albums },
    { id: 'show', label: text.spotify.podcasts },
  ]
  return (
    <div className="sp-scroll">
      <h2 className="sp-page-title">{text.spotify.library}</h2>
      {asked.failed && <Failed onRetry={asked.retry} />}
      <div className="sp-library-filters">
        {filter && (
          <button
            type="button"
            className="sp-chip sp-chip-clear"
            aria-label={text.spotify.filters.all}
            onClick={() => setFilter(null)}
          >
            <CloseGlyph />
          </button>
        )}
        <Chips
          options={filter ? options.filter((o) => o.id === filter) : options}
          chosen={filter}
          onChoose={(id) => setFilter(filter === id ? null : id)}
        />
      </div>
      <div className="sp-library-order">
        <span className="sp-sort">
          <SortGlyph />
          {text.spotify.recents}
        </span>
        <button
          type="button"
          className="sp-icon-button"
          aria-label={grid ? text.spotify.listView : text.spotify.gridView}
          onClick={() => setGrid(!grid)}
        >
          {grid ? <ListGlyph /> : <GridGlyph />}
        </button>
      </div>
      {!items && !asked.failed ? <RowsSkeleton /> : <LibraryItems items={shown} grid={grid} />}
    </div>
  )
}

/** 音樂庫內容本體：同一批項目，格狀用卡片、列表用行。 */
function LibraryItems({ items, grid }: { items: SpotifyItem[]; grid: boolean }) {
  if (grid) {
    return (
      <div className="sp-grid">
        {items.map((item) => (
          <Card key={item.uri} item={item} onOpen={openItem} />
        ))}
      </div>
    )
  }
  return (
    <div className="sp-rows">
      {items.map((item) => (
        <ItemRow key={item.uri} item={item} onOpen={openItem} />
      ))}
    </div>
  )
}

/* ------------------------------------------------------ 歌單／專輯／藝人頁 */

// 頁首標題字級按名稱長度分三檔，短名可以更大。
function titleSize(name: string): string {
  if (name.length <= 12) return 'huge'
  if (name.length <= 22) return 'large'
  return 'long'
}

/** 頁面的播放鍵：本頁歌曲播放中時顯示暫停圖示。 */
function PlayButton({ item, tracks }: { item: SpotifyItem; tracks: SpotifyTrack[] }) {
  const text = useText()
  const { playing } = usePlaysFrom(item.uri)
  return (
    <button
      type="button"
      className="sp-play"
      aria-label={playing ? text.pause : text.play}
      onClick={() => playOrPause(item, tracks)}
    >
      {playing ? <PauseGlyph /> : <PlayGlyph />}
    </button>
  )
}

function ShuffleButton() {
  const text = useText()
  const shuffle = useSpotify((state) => state.playback?.shuffle ?? false)
  return (
    <button
      type="button"
      className={shuffle ? 'sp-icon-button sp-toggle on' : 'sp-icon-button sp-toggle'}
      aria-label={text.spotify.shuffle}
      aria-pressed={shuffle}
      onClick={toggleShuffle}
    >
      <ShuffleGlyph />
    </button>
  )
}

/** 加入／移出音樂庫的按鈕；已收藏時顯示完成狀態。 */
function SaveButton({ item }: { item: SpotifyItem }) {
  const text = useText()
  const saved = useSaved(item.uri, item.saved)
  return (
    <button
      type="button"
      className={saved ? 'sp-icon-button sp-add added' : 'sp-icon-button sp-add'}
      aria-label={text.spotify.addToLibrary}
      aria-pressed={saved}
      onClick={() =>
        toggleSaved(item.uri, saved, {
          added: text.spotify.addedToLibrary,
          removed: text.spotify.removedFromLibrary,
        })
      }
    >
      <AddGlyph added={saved} />
    </button>
  )
}

/**
 * 歌單、專輯或「已按讚的歌曲」頁。歌曲分批取得（Spotify 每次回 50 或 100 首），
 * 捲動接近底部時自動載入下一批。專輯顯示曲序編號而不顯示封面，歌單則相反。
 * 自己的歌單與「已按讚的歌曲」不顯示收藏按鈕。
 */
function CollectionPage({ uri }: { uri: string }) {
  const text = useText()
  const asked = useAsked({ ask: 'collection', uri })
  const page = asked.answer
  const more = useMore(page, page?.more, (from) =>
    ask({ ask: 'collection', uri, more: from }).then((next) => ({ items: next.tracks, more: next.more })),
  )

  if (asked.failed) return <FailedPage onRetry={asked.retry} />
  if (!page) return <PageSkeleton />

  const { item } = page
  const tracks = more.items.length > 0 ? [...page.tracks, ...more.items] : page.tracks
  const album = item.kind === 'album'
  const totalLength = tracks.reduce((sum, track) => sum + track.duration, 0)
  // 頁首資訊行：擁有者、年份、歌曲數（未知總數時附已載入歌曲的總長度）。
  const meta = [
    page.owner,
    page.year,
    `${text.spotify.songCount(item.songs ?? tracks.length)}${item.songs ? '' : `, ${text.spotify.length(totalLength)}`}`,
  ].filter(Boolean)

  const loadNearEnd = (event: UIEvent<HTMLDivElement>) => {
    const element = event.currentTarget
    if (element.scrollTop + element.clientHeight > element.scrollHeight - element.clientHeight * 0.8) more.load()
  }

  return (
    <div className="sp-scroll sp-page" style={{ '--page': item.color } as CSSProperties} onScroll={loadNearEnd}>
      <header className="sp-header">
        <Cover item={item} className="sp-header-cover" />
        <div className="sp-header-text">
          <span className="sp-header-kind">{text.spotify.kinds[item.kind === 'track' ? 'song' : item.kind]}</span>
          <h2 className={`sp-header-name ${titleSize(item.name)}`}>{item.name}</h2>
          {page.description && <p className="sp-header-description">{page.description}</p>}
          <p className="sp-header-meta">
            {meta.map((part, i) => (
              <span key={i} className={i === 0 && page.owner ? 'sp-owner' : undefined}>
                {part}
              </span>
            ))}
          </p>
        </div>
      </header>
      <div className="sp-actions">
        <PlayButton item={item} tracks={tracks} />
        <ShuffleButton />
        {item.kind !== 'liked' && page.owner !== 'You' && <SaveButton item={item} />}
      </div>
      <div className="sp-tracks">
        {tracks.map((track, index) => (
          <TrackRow
            key={`${track.uri}:${index}`}
            track={track}
            number={album ? index + 1 : null}
            contextUri={item.uri}
            cover={!album}
            onPlay={() => playFrom(item, tracks, index)}
          />
        ))}
      </div>
    </div>
  )
}

/** 藝人頁：認證標記、每月聽眾、追蹤按鈕、熱門歌曲與唱片目錄。 */
function ArtistPage({ uri }: { uri: string }) {
  const text = useText()
  const asked = useAsked({ ask: 'artist', uri })
  const page = asked.answer
  const following = useSaved(uri, page?.item.saved)

  if (asked.failed) return <FailedPage onRetry={asked.retry} />
  if (!page) return <PageSkeleton round />

  const { item } = page
  const listeners = new Intl.NumberFormat(text.locale).format(page.listeners)
  return (
    <div className="sp-scroll sp-page" style={{ '--page': item.color } as CSSProperties}>
      <header className="sp-header sp-artist-header">
        <Cover item={item} className="sp-header-cover" />
        <div className="sp-header-text">
          {page.verified && (
            <span className="sp-verified">
              <VerifiedGlyph />
              {text.spotify.verified}
            </span>
          )}
          <h2 className={`sp-header-name ${titleSize(item.name)}`}>{item.name}</h2>
          <p className="sp-header-meta">
            <span>{text.spotify.monthlyListeners(listeners)}</span>
          </p>
        </div>
      </header>
      <div className="sp-actions">
        <PlayButton item={item} tracks={page.popular} />
        <ShuffleButton />
        <button
          type="button"
          className={following ? 'sp-pill outline small on' : 'sp-pill outline small'}
          aria-pressed={following}
          onClick={() =>
            toggleSaved(uri, following, {
              added: text.spotify.addedToLibrary,
              removed: text.spotify.removedFromLibrary,
            })
          }
        >
          {following ? text.spotify.following : text.spotify.follow}
        </button>
      </div>
      <section className="sp-section">
        <div className="sp-section-head">
          <h3>{text.spotify.popular}</h3>
        </div>
        <div className="sp-tracks">
          {page.popular.map((track, index) => (
            <TrackRow
              key={track.uri}
              track={track}
              number={index + 1}
              contextUri={item.uri}
              cover
              onPlay={() => playFrom(item, page.popular, index)}
            />
          ))}
        </div>
      </section>
      <Shelf title={text.spotify.discography} items={page.releases} onOpen={openItem} />
    </div>
  )
}
