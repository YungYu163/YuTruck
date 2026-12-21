import { type CSSProperties, type ReactNode, type UIEvent, useEffect, useState } from 'react'
import { useText } from '../../state/text'
import {
  CloseGlyph,
  FillGlyph,
  HistoryGlyph,
  PlayGlyph,
  RadioGlyph,
  SaveGlyph,
  SearchGlyph,
  ShuffleGlyph,
} from './glyphs'
import { useMore } from '../more'
import { Cover, Failed, Section, Skeletons, SongRow } from './parts'
import {
  type View,
  type YouTubeMusicCollection,
  type YouTubeMusicItem,
  type YouTubeMusicSection,
  type YouTubeMusicShelf,
  ask,
  forget,
  openItem,
  openPage,
  playWatch,
  remember,
  save,
  signIn,
  trackOf,
  useAccount,
  useAsked,
  useSaved,
  useShownAgain,
  useYouTubeMusic,
} from './youtubeMusic'

/**
 * 本檔是 YouTube Music 的各個頁面：三個分頁的根頁（首頁、探索、資料庫）、
 * 搜尋歷史與打字建議、搜尋結果，以及疊在分頁之上的專輯／播放清單頁、
 * 藝人頁與瀏覽頁。資料一律經 useAsked／useMore 向主機索取，本檔只負責呈現
 * 與把用戶操作轉交 youtubeMusic.ts 的動作；大字大按鈕的深青樣式由 CSS 組負責，
 * 這裡只保證 class 齊全。
 */

// --- 共用小元件 -----------------------------------------------------------------

/** 頁面捲動容器：接近底部時要求載入更多（onEnd），並回報捲動位置（onScrolled）。 */
function Scroll({
  children,
  onEnd,
  onScrolled,
  className = '',
}: {
  children: ReactNode
  onEnd?(): void
  onScrolled?(top: number, element: HTMLDivElement): void
  className?: string
}) {
  const handleScroll = (event: UIEvent<HTMLDivElement>) => {
    const element = event.currentTarget
    onScrolled?.(element.scrollTop, element)
    // 距底部不足一屏的八成時先行載入，避免捲到底才開始等。
    if (onEnd && element.scrollTop + element.clientHeight > element.scrollHeight - element.clientHeight * 0.8) {
      onEnd()
    }
  }
  return (
    <div className={`ytm-scroll ${className}`} onScroll={handleScroll}>
      {children}
    </div>
  )
}

/** 等待回答的頁面內容：有答案顯示答案，失敗顯示重試，未到顯示骨架。 */
function Answered<A>({
  asked,
  rows,
  children,
}: {
  asked: { answer: A | null; failed: boolean; retry(): void }
  rows?: boolean
  children(answer: A): ReactNode
}) {
  if (asked.answer) return <>{children(asked.answer)}</>
  if (asked.failed) return <Failed onRetry={asked.retry} />
  return <Skeletons rows={rows} />
}

/** 一排可切換的標籤（首頁情緒、搜尋種類、資料庫分類共用同一種呈現）。 */
function ChipRow<T extends string>({
  options,
  chosen,
  onChoose,
}: {
  options: readonly { value: T; label: string }[]
  chosen: T | null
  onChoose(value: T | null): void
}) {
  return (
    <div className="ytm-chips">
      {options.map((option) => {
        const on = option.value === chosen
        return (
          <button
            key={option.label}
            type="button"
            className={on ? 'ytm-chip on' : 'ytm-chip'}
            onClick={() => onChoose(on ? null : option.value)}
          >
            {option.label}
          </button>
        )
      })}
    </div>
  )
}

/** 一串內容區塊（貨架），首頁、探索、藝人、瀏覽頁共用。 */
function SectionList({ sections }: { sections: YouTubeMusicSection[] }) {
  return (
    <>
      {sections.map((section, index) => (
        <Section key={`${section.title}-${index}`} section={section} />
      ))}
    </>
  )
}

/** 歌曲列清單；專輯頁要顯示曲目編號時傳入 numbered。 */
function SongList({ items, numbered = false }: { items: YouTubeMusicItem[]; numbered?: boolean }) {
  return (
    <div className="ytm-songs">
      {items.map((item, index) => (
        <SongRow
          key={`${item.browse?.id ?? item.video ?? item.title}-${index}`}
          item={item}
          number={numbered ? item.rank || String(index + 1) : undefined}
        />
      ))}
    </div>
  )
}

// --- 分頁根頁 -------------------------------------------------------------------

/** 首頁：情緒標籤（選了就看該情緒的首頁），其下是貨架，捲動時載入更多。 */
export function Home({ shown }: { shown: boolean }) {
  const chip = useYouTubeMusic((state) => state.chip)
  const asked = useAsked({ ask: 'home', ...(chip ? { chip } : {}) }, useShownAgain(shown))
  const page = asked.answer
  const more = useMore(page, page?.more, (token) =>
    ask({ ask: 'home', more: token }).then((next) => ({
      items: next.sections,
      more: next.more,
    })),
  )

  // 首頁背景圖由主畫面繪製（墊在頂欄後），這裡把目前情緒的圖交給它。
  const background = page?.background ?? null
  useEffect(() => {
    if (page) useYouTubeMusic.setState({ backdrop: background })
  }, [page, background])

  // 捲動時背景圖跟著上移：把捲動距離寫成 CSS 變數交給樣式處理。
  const trackScroll = (top: number, element: HTMLDivElement) =>
    element.closest<HTMLElement>('.ytm-app')?.style.setProperty('--home-scrolled', `${Math.round(top)}px`)

  return (
    <Scroll onEnd={more.load} onScrolled={trackScroll}>
      {page && page.chips.length > 0 && (
        <ChipRow
          options={page.chips.map((each) => ({
            value: each.params ?? '',
            label: each.label,
          }))}
          chosen={chip}
          onChoose={(value) => useYouTubeMusic.setState({ chip: value || null })}
        />
      )}
      <Answered asked={asked}>
        {(answer) => (
          <>
            <SectionList sections={[...answer.sections, ...more.items]} />
            {more.asking && <Skeletons shelves={1} />}
          </>
        )}
      </Answered>
    </Scroll>
  )
}

/** 探索：新發行、排行榜等貨架，一次載入。 */
export function Explore() {
  const asked = useAsked({ ask: 'explore' })
  return (
    <Scroll>
      <Answered asked={asked}>{(page) => <SectionList sections={page.sections} />}</Answered>
    </Scroll>
  )
}

const SHELVES: YouTubeMusicShelf[] = ['playlists', 'songs', 'albums', 'artists', 'subscriptions', 'history']

/** 資料庫：已登入顯示分類標籤與內容；未登入顯示登入邀請。 */
export function Library({ shown }: { shown: boolean }) {
  const words = useText().youtubeMusic
  const account = useAccount()
  const signingIn = useYouTubeMusic((state) => state.signingIn)
  const [shelf, setShelf] = useState<YouTubeMusicShelf>('playlists')
  const asked = useAsked(account === 'in' ? { ask: 'library', shelf } : null, useShownAgain(shown))

  if (account !== 'in') {
    return (
      <Scroll className="ytm-pitch-page">
        {account === 'out' && (
          <div className="ytm-pitch">
            <h2>{words.libraryPitch.title}</h2>
            <p>{words.libraryPitch.text}</p>
            <button type="button" className="ytm-pill white" onClick={signIn} disabled={signingIn}>
              {words.signIn}
            </button>
          </div>
        )}
      </Scroll>
    )
  }

  return (
    <Scroll className="ytm-library">
      <ChipRow
        options={SHELVES.map((each) => ({
          value: each,
          label: words.shelves[each],
        }))}
        chosen={shelf}
        onChoose={(value) => value && setShelf(value)}
      />
      <Answered asked={asked} rows={shelf === 'songs' || shelf === 'history'}>
        {(page) =>
          page.sections.some((section) => section.items.length > 0) ? (
            <SectionList sections={page.sections} />
          ) : (
            <p className="ytm-note">{words.empty}</p>
          )
        }
      </Answered>
    </Scroll>
  )
}

// --- 搜尋 -----------------------------------------------------------------------

/** 搜尋根頁（未打字）：過往搜尋，最新在前，可逐項刪除。 */
export function Search({ onSearch }: { onSearch(query: string): void }) {
  const words = useText().youtubeMusic
  const searches = useYouTubeMusic((state) => state.searches)
  return (
    <Scroll>
      <div className="ytm-history">
        {searches.map((query) => (
          <div key={query} className="ytm-history-row">
            <button type="button" className="ytm-history-words" onClick={() => onSearch(query)}>
              <HistoryGlyph size={26} />
              <span>{query}</span>
            </button>
            <button type="button" className="ytm-round small" aria-label={words.remove} onClick={() => forget(query)}>
              <CloseGlyph size={22} />
            </button>
          </div>
        ))}
      </div>
    </Scroll>
  )
}

/** 打字中：建議字詞（可直接搜尋或填入欄位），以及即時命中的歌曲。 */
export function Typing({
  query,
  onSearch,
  onFill,
  onPicked,
}: {
  query: string
  onSearch(query: string): void
  onFill(query: string): void
  onPicked(): void
}) {
  // 停頓片刻才索取建議，避免每個字都問一次。
  const [settled, setSettled] = useState(query)
  useEffect(() => {
    const timer = setTimeout(() => setSettled(query), 220)
    return () => clearTimeout(timer)
  }, [query])
  const asked = useAsked(settled.trim() ? { ask: 'suggest', query: settled } : null)
  const found = asked.answer

  return (
    <Scroll>
      <div className="ytm-history">
        {(found?.texts ?? []).map((suggestion) => (
          <div key={suggestion} className="ytm-history-row">
            <button type="button" className="ytm-history-words" onClick={() => onSearch(suggestion)}>
              <SearchGlyph size={26} />
              <span>{suggestion}</span>
            </button>
            <button
              type="button"
              className="ytm-round small"
              aria-label={suggestion}
              onClick={() => onFill(suggestion)}
            >
              <FillGlyph size={22} />
            </button>
          </div>
        ))}
      </div>
      {(found?.items.length ?? 0) > 0 && (
        // 點選命中歌曲時先收起鍵盤（捕獲階段），再讓歌曲列處理播放。
        <div className="ytm-songs" onClickCapture={onPicked}>
          {found?.items.map((item, index) => (
            <SongRow key={`${item.title}-${index}`} item={item} />
          ))}
        </div>
      )}
    </Scroll>
  )
}

/** 搜尋結果：種類標籤、最佳結果連同其歌曲、其餘結果，捲動載入更多。 */
function Results({ query }: { query: string }) {
  const words = useText().youtubeMusic
  const [filter, setFilter] = useState<string | null>(null)
  const asked = useAsked({
    ask: 'search',
    query,
    ...(filter ? { filter } : {}),
  })
  const found = asked.answer
  const more = useMore(found, found?.more, (token) =>
    ask({
      ask: 'search',
      query,
      ...(filter ? { filter } : {}),
      more: token,
    }).then((next) => ({
      items: next.items,
      more: next.more,
    })),
  )
  // 結果頁一出現，這次搜尋便記入歷史（不論由哪條路徑到達）。
  useEffect(() => remember(query), [query])

  return (
    <Scroll onEnd={more.load}>
      {found && found.chips.length > 0 && (
        <ChipRow
          options={found.chips.map((each) => ({
            value: each.params ?? '',
            label: each.label,
          }))}
          chosen={filter}
          onChoose={(value) => setFilter(value || null)}
        />
      )}
      <Answered asked={asked} rows>
        {(answer) =>
          answer.items.length === 0 && !answer.top ? (
            <p className="ytm-note">{words.noResults}</p>
          ) : (
            <>
              {answer.top && <TopResult item={answer.top} songs={answer.topSongs} />}
              <SongList items={[...answer.items, ...more.items]} />
              {more.asking && <Skeletons shelves={1} rows />}
            </>
          )
        }
      </Answered>
    </Scroll>
  )
}

/** 最佳結果：大卡（藝人是圓圖）連播放鈕，旁邊列出其歌曲。 */
function TopResult({ item, songs }: { item: YouTubeMusicItem; songs: YouTubeMusicItem[] }) {
  const words = useText().youtubeMusic
  const playTop = (event: { stopPropagation(): void }) => {
    event.stopPropagation()
    if (item.play) playWatch(item.play, item.video ? trackOf(item) : null)
  }
  return (
    <section className="ytm-top">
      <h2>{words.topResult}</h2>
      <div className="ytm-top-body">
        <div role="button" tabIndex={0} className="ytm-top-card" onClick={() => openItem(item)}>
          <Cover item={item} className="ytm-top-cover" />
          <span className="ytm-top-text">
            <span className="ytm-top-title">{item.title}</span>
            <span className="ytm-top-sub">{item.subtitle}</span>
            {item.play && (
              <button type="button" className="ytm-pill white" onClick={playTop}>
                <PlayGlyph size={24} />
                {words.play}
              </button>
            )}
          </span>
        </div>
        {songs.length > 0 && <SongList items={songs} />}
      </div>
    </section>
  )
}

// --- 疊在分頁之上的頁面 -----------------------------------------------------------

/**
 * 清單開始播放、尚未知道實際歌曲時，先以清單本身充當「正在播放」的顯示。
 */
function listShown(collection: YouTubeMusicCollection) {
  return {
    video: '',
    title: collection.title,
    artists: collection.by,
    album: '',
    ...(collection.image ? { image: collection.image } : {}),
    duration: 0,
    kind: 'song' as const,
    like: 'none' as const,
    hasVideo: false,
  }
}

/** 專輯／播放清單頁：左邊封面與資料、操作鈕，右邊曲目（捲動載入更多）與相關貨架。 */
function CollectionPage({ item }: { item: YouTubeMusicItem }) {
  const asked = useAsked(item.browse ? { ask: 'collection', id: item.browse.id } : null)
  const found = asked.answer
  const more = useMore(found, found?.more, (token) =>
    ask({ ask: 'collection', id: item.browse?.id ?? '', more: token }).then((next) => ({
      items: next.tracks,
      more: next.more,
    })),
  )
  const saved = useSaved(found?.playlist, found?.saved)
  const isAlbum = (found?.kind ?? item.kind) === 'album'

  return (
    <Scroll onEnd={more.load} className="ytm-collection">
      <aside className="ytm-collection-side">
        <Cover
          item={{
            title: found?.title ?? item.title,
            kind: item.kind,
            image: found?.image ?? item.image,
          }}
          className="ytm-collection-cover"
        />
        <h1>{found?.title ?? item.title}</h1>
        {found && (
          <>
            {found.by &&
              (found.byPage ? (
                <button
                  type="button"
                  className="ytm-link"
                  onClick={() => found.byPage && openPage('artist', found.byPage, found.by)}
                >
                  {found.by}
                </button>
              ) : (
                <span className="ytm-collection-by">{found.by}</span>
              ))}
            <span className="ytm-collection-line">{found.subtitle}</span>
            <span className="ytm-collection-line">{found.second}</span>
            {found.description && <p className="ytm-collection-words">{found.description}</p>}
            <CollectionActions found={found} saved={saved} />
          </>
        )}
      </aside>
      <div className="ytm-collection-songs">
        <Answered asked={asked} rows>
          {(answer) => (
            <>
              <SongList items={[...answer.tracks, ...more.items]} numbered={isAlbum} />
              {more.asking && <Skeletons shelves={1} rows />}
              <SectionList sections={answer.sections} />
            </>
          )}
        </Answered>
      </div>
    </Scroll>
  )
}

/** 專輯／播放清單的操作列：播放、隨機、儲存至資料庫、電台；有什麼顯示什麼。 */
function CollectionActions({ found, saved }: { found: YouTubeMusicCollection; saved: boolean }) {
  const words = useText().youtubeMusic
  return (
    <div className="ytm-actions">
      {found.play && (
        <button
          type="button"
          className="ytm-pill white"
          onClick={() =>
            found.play && playWatch(found.play, found.tracks[0] ? trackOf(found.tracks[0]) : listShown(found))
          }
        >
          <PlayGlyph size={24} />
          {words.play}
        </button>
      )}
      {found.shuffle && (
        <button
          type="button"
          className="ytm-round"
          aria-label={words.shuffle}
          onClick={() => found.shuffle && playWatch(found.shuffle, listShown(found))}
        >
          <ShuffleGlyph size={26} />
        </button>
      )}
      {found.playlist && found.saved !== undefined && (
        <button
          type="button"
          className={saved ? 'ytm-round on' : 'ytm-round'}
          aria-label={saved ? words.inLibrary : words.save}
          aria-pressed={saved}
          onClick={() =>
            found.playlist &&
            save(found.playlist, !saved, {
              saved: words.saved,
              removed: words.removed,
            })
          }
        >
          <SaveGlyph size={26} saved={saved} />
        </button>
      )}
      {found.radio && (
        <button
          type="button"
          className="ytm-round"
          aria-label={words.radio}
          onClick={() => found.radio && playWatch(found.radio, listShown(found))}
        >
          <RadioGlyph size={26} />
        </button>
      )}
    </div>
  )
}

/** 藝人頁：寬幅圖片墊在名字之後，隨機與電台鈕，其下是貨架。 */
function ArtistPage({ item }: { item: YouTubeMusicItem }) {
  const words = useText().youtubeMusic
  const asked = useAsked(item.browse ? { ask: 'artist', id: item.browse.id } : null)
  const found = asked.answer
  const image = found?.image ?? item.image
  // 隨機／電台開始時先以藝人名字充當正在播放的顯示。
  const shownAs = (title: string) => listShown({ title, by: '', image } as YouTubeMusicCollection)

  return (
    <Scroll className="ytm-artist">
      <header className={image ? 'ytm-artist-head' : 'ytm-artist-head plain'}>
        {image && <img src={image} alt="" draggable={false} />}
        <div className="ytm-artist-name">
          <h1>{found?.name ?? item.title}</h1>
          {found?.subscribers && <span>{words.subscribers(found.subscribers)}</span>}
          {found && (
            <div className="ytm-actions">
              {found.shuffle && (
                <button
                  type="button"
                  className="ytm-pill white"
                  onClick={() => found.shuffle && playWatch(found.shuffle, shownAs(found.name))}
                >
                  <ShuffleGlyph size={24} />
                  {words.shuffle}
                </button>
              )}
              {found.radio && (
                <button
                  type="button"
                  className="ytm-pill outline"
                  onClick={() => found.radio && playWatch(found.radio, shownAs(found.name))}
                >
                  <RadioGlyph size={24} />
                  {words.radio}
                </button>
              )}
            </div>
          )}
        </div>
      </header>
      <Answered asked={asked}>{(page) => <SectionList sections={page.sections} />}</Answered>
    </Scroll>
  )
}

/** 瀏覽頁（情緒、新發行、排行榜、貨架的「更多」）：標題加貨架。 */
function BrowsePage({ view }: { view: Extract<View, { kind: 'browse' }> }) {
  const asked = useAsked({ ask: 'browse', page: view.page })
  return (
    <Scroll>
      <h1 className="ytm-page-title" style={view.color ? ({ '--mood': view.color } as CSSProperties) : undefined}>
        {asked.answer?.title || view.title}
      </h1>
      <Answered asked={asked}>{(page) => <SectionList sections={page.sections} />}</Answered>
    </Scroll>
  )
}

/** 疊在分頁之上的頁面，依種類分派；資料庫種類不在此呈現（它就是資料庫分頁本身）。 */
export function Page({ view }: { view: View }) {
  switch (view.kind) {
    case 'collection':
      return <CollectionPage item={view.item} />
    case 'artist':
      return <ArtistPage item={view.item} />
    case 'browse':
      return <BrowsePage view={view} />
    case 'results':
      return <Results query={view.query} />
    case 'library':
      return null
  }
}
