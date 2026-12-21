// Spotify 車機應用的外殼：頂欄（三個分頁入口加搜尋）、分頁內容層、底部浮動元素。
// 內容頁在 pages.tsx，共用零件在 parts.tsx，狀態與 host 指令在 spotify.ts。
// 本檔不設定面板定位——面板如何擺放由駕駛室外殼決定，這裡只填滿外殼給的範圍。
import { type ReactNode, useEffect, useState } from 'react'
import { useKeyboard } from '../../keyboard/store'
import { TextField } from '../../keyboard/TextField'
import { useText } from '../../state/text'
import { AccountButtons, LogInPrompt, PreviewBanner } from './account'
import { BackGlyph, BrowseGlyph, HomeGlyph, LibraryGlyph, SearchGlyph } from './glyphs'
import { MiniPlayer, NowPlaying } from './NowPlaying'
import { Browse, Home, Library, Page, Typing, Wash } from './pages'
import { goBack, openTab, openView, showToast, type Tab, useSongsEnd, useSpotify, useWebPlayer } from './spotify'
import '@fontsource-variable/figtree'
import './spotify.css'

// 搜尋欄在鍵盤系統中的識別碼；鍵盤目前綁定這個欄位時，視為正在輸入。
const SEARCH_FIELD = 'spotify-search'
const TABS: readonly Tab[] = ['home', 'search', 'library']

/**
 * Spotify 應用主體。
 *
 * 頂欄由左至右：返回（有上一頁時）或首頁、搜尋欄（尾端是瀏覽按鈕）、音樂庫、帳戶按鈕。
 * 三個分頁各自保留自己的頁面堆疊，切換分頁不會遺失捲動位置與已開啟的頁面；
 * 輸入搜尋字時，內容區改顯示即時結果，底部浮動元素讓位給鍵盤。
 */
export function SpotifyApp() {
  const text = useText()
  const tab = useSpotify((state) => state.tab)
  const views = useSpotify((state) => state.views)
  const unplayed = useSpotify((state) => state.unplayed)
  const [query, setQuery] = useState('')
  const typing = useKeyboard((state) => state.field?.id === SEARCH_FIELD)

  // 網頁播放器與「歌曲播完自動下一首」的監聽，整個應用生命週期只掛一次。
  useWebPlayer()
  useSongsEnd()

  // Spotify 未能確認的播放，以提示訊息告知玩家（每次失敗都提示一次）。
  useEffect(() => {
    if (unplayed > 0) showToast(text.spotify.cantPlay)
  }, [unplayed, text])

  // 一按下搜尋欄便視為前往搜尋分頁，令即時結果層有正確的歸屬。
  useEffect(() => {
    if (typing) useSpotify.setState({ tab: 'search' })
  }, [typing])

  const stopTyping = () => useKeyboard.getState().detach(SEARCH_FIELD)

  // 送出搜尋：空白不處理；其餘收起鍵盤、切到搜尋分頁並開啟結果頁。
  const submitSearch = (wanted: string) => {
    const trimmed = wanted.trim()
    if (!trimmed) return
    setQuery(trimmed)
    stopTyping()
    useSpotify.setState({ tab: 'search' })
    openView({ kind: 'results', query: trimmed })
  }

  const switchTab = (to: Tab) => {
    stopTyping()
    openTab(to)
  }

  // 瀏覽按鈕：清空搜尋字並回到搜尋分頁的根頁（已在搜尋分頁時，連同其頁面堆疊一併清空）。
  const openBrowse = () => {
    setQuery('')
    switchTab('search')
    if (tab === 'search') useSpotify.setState({ views: { ...views, search: [] } })
  }

  const stacked = views[tab].length > 0

  return (
    <section className="app-panel spotify-app" aria-label={text.apps.spotify}>
      <Wash tab={tab} typing={typing} />
      <TopBar
        tab={tab}
        typing={typing}
        stacked={stacked}
        browseAtRoot={tab === 'search' && !stacked && !typing}
        query={query}
        onQueryChange={setQuery}
        onSubmitSearch={() => submitSearch(query)}
        onSwitchTab={switchTab}
        onBrowse={openBrowse}
      />
      <div className="sp-body">
        {TABS.map((each) => (
          <TabLayers key={each} tab={each} shown={each === tab && !typing} onSearch={submitSearch} />
        ))}
        {typing && (
          <Layer shown opened={false}>
            <Typing query={query} onPicked={stopTyping} />
          </Layer>
        )}
      </div>
      {/* 底部浮動元素在鍵盤出現時讓位；提示訊息輸入期間不顯示，避免被鍵盤遮擋。 */}
      <MiniPlayer aside={typing} />
      <PreviewBanner aside={typing} />
      {!typing && <Toast />}
      <NowPlaying />
      <LogInPrompt />
    </section>
  )
}

/* ------------------------------------------------------------------ 頂欄 */

interface TopBarProps {
  tab: Tab
  typing: boolean
  /** 目前分頁是否有堆疊頁面（決定左上角是返回還是首頁）。 */
  stacked: boolean
  /** 是否正停留在搜尋分頁根頁（瀏覽按鈕亮起）。 */
  browseAtRoot: boolean
  query: string
  onQueryChange(query: string): void
  onSubmitSearch(): void
  onSwitchTab(tab: Tab): void
  onBrowse(): void
}

function TopBar(props: TopBarProps) {
  const text = useText()
  const { tab, typing, stacked } = props
  const homeOn = tab === 'home' && !typing
  const libraryOn = tab === 'library' && !typing
  return (
    <div className="sp-top">
      {stacked && !typing ? (
        <button type="button" className="sp-round" aria-label={text.spotify.back} onClick={goBack}>
          <BackGlyph />
        </button>
      ) : (
        <button
          type="button"
          className={homeOn ? 'sp-round on' : 'sp-round'}
          aria-label={text.spotify.home}
          aria-pressed={tab === 'home'}
          onClick={() => props.onSwitchTab('home')}
        >
          <HomeGlyph on={homeOn} />
        </button>
      )}
      <div className={typing ? 'sp-search typing' : 'sp-search'}>
        <TextField
          id={SEARCH_FIELD}
          value={props.query}
          onChange={props.onQueryChange}
          onSubmit={props.onSubmitSearch}
          returnKind="search"
          hint={text.spotify.whatToPlay}
          label={text.spotify.whatToPlay}
          icon={<SearchGlyph />}
        />
        <span className="sp-search-rule" />
        <button
          type="button"
          className={props.browseAtRoot ? 'sp-browse-button on' : 'sp-browse-button'}
          aria-label={text.spotify.browse}
          onClick={props.onBrowse}
        >
          <BrowseGlyph />
        </button>
      </div>
      <button
        type="button"
        className={libraryOn ? 'sp-round on' : 'sp-round'}
        aria-label={text.spotify.library}
        aria-pressed={tab === 'library'}
        onClick={() => props.onSwitchTab('library')}
      >
        <LibraryGlyph on={libraryOn} />
      </button>
      {!typing && <AccountButtons />}
    </div>
  )
}

/* -------------------------------------------------------------- 內容層 */

/**
 * 一個分頁的全部層次：根頁在底，堆疊頁逐層蓋上，只有最頂一層在分頁顯示時可見。
 * 所有層都保持掛載，離開再回來時捲動位置與內容原封不動。
 */
function TabLayers({ tab, shown, onSearch }: { tab: Tab; shown: boolean; onSearch(query: string): void }) {
  const views = useSpotify((state) => state.views[tab])
  const root =
    tab === 'home' ? <Home /> : tab === 'search' ? <Browse onSearch={onSearch} /> : <Library />
  return (
    <>
      <Layer shown={shown && views.length === 0} opened={false}>
        {root}
      </Layer>
      {views.map((view, index) => (
        <Layer key={view.id} shown={shown && index === views.length - 1} opened>
          <Page view={view} />
        </Layer>
      ))}
    </>
  )
}

/**
 * 單一內容層。新開啟的頁面由側面滑入；重新顯示的舊頁（返回、切回分頁）只淡入，
 * 避免玩家誤以為自己去了新地方。滑入動畫完結後清除「新頁」標記。
 */
function Layer({ shown, opened, children }: { shown: boolean; opened: boolean; children: ReactNode }) {
  const [fresh, setFresh] = useState(opened)
  const className = !shown ? 'sp-layer away' : fresh ? 'sp-layer fresh' : 'sp-layer'
  return (
    <div
      className={className}
      onAnimationEnd={(event) => {
        if (event.target === event.currentTarget) setFresh(false)
      }}
    >
      {children}
    </div>
  )
}

/** 短暫提示（例如「已加入已按讚的歌曲」），浮在迷你播放器之上。 */
function Toast() {
  const toast = useSpotify((state) => state.toast)
  if (!toast) return null
  return (
    <p key={toast.id} className="sp-toast" role="status">
      {toast.text}
    </p>
  )
}
