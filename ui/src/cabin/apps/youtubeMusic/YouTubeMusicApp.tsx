import { type ReactNode, useEffect, useRef, useState } from 'react'
import { useKeyboard } from '../../keyboard/store'
import { TextField } from '../../keyboard/TextField'
import { googleLanguage, useText } from '../../state/text'
import { BackGlyph, ExploreGlyph, HomeGlyph, LibraryGlyph, MarkGlyph, PersonGlyph, SearchGlyph } from './glyphs'
import { MiniPlayer, NowPlaying, SongMenu } from './NowPlaying'
import { Explore, Home, Library, Page, Search, Typing } from './pages'
import {
  type Tab,
  TABS,
  goBack,
  openTab,
  openView,
  remember,
  showToast,
  signIn,
  signOut,
  useAccount,
  useSongsEnd,
  useWebPlayer,
  useYouTubeMusic,
} from './youtubeMusic'
import './youtubeMusic.css'

// 搜尋欄在鍵盤系統中的識別碼；鍵盤是否正為本欄開啟，決定打字建議層是否顯示。
const SEARCH_FIELD = 'youtube-music-search'
// 底部列只有三個分頁，搜尋是第四個「分頁」：它同樣保留自己的頁面堆疊，只是入口在頂欄。
const EVERY_TAB: readonly Tab[] = [...TABS, 'search']

/**
 * YouTube Music 主畫面（駕駛室尺寸）。
 *
 * 版面由上而下：頂欄（品牌／返回、搜尋欄或搜尋鈕、登入或帳戶）、內容層、
 * 迷你播放器、底部分頁列。正在播放、歌曲選單、登入提示與提示訊息疊在最上。
 * 開啟邏輯（播放器啟動、鍵盤接管）維持原樣，本檔只負責組裝與導航狀態。
 */
export function YouTubeMusicApp() {
  const text = useText()
  const words = text.youtubeMusic
  const tab = useYouTubeMusic((state) => state.tab)
  const views = useYouTubeMusic((state) => state.views)
  const account = useAccount()
  const signingIn = useYouTubeMusic((state) => state.signingIn)
  const nowPlaying = useYouTubeMusic((state) => state.nowPlaying)
  const backdrop = useYouTubeMusic((state) => state.backdrop)
  const unplayed = useYouTubeMusic((state) => state.unplayed)

  const [query, setQuery] = useState('')
  // 進入搜尋前所在的分頁：關閉搜尋時回到那裡，而不是一律回首頁。
  const [cameFrom, setCameFrom] = useState<Tab>('home')
  const typing = useKeyboard((state) => state.field?.id === SEARCH_FIELD)

  useWebPlayer(googleLanguage(text.locale))
  useSongsEnd()

  // 播放未獲確認時提示一次；計數每增加一次便再提示。
  useEffect(() => {
    if (unplayed > 0) showToast(words.cantPlay)
  }, [unplayed, text])

  // 鍵盤一為搜尋欄開啟，畫面即切到搜尋分頁（建議層疊在其上）。
  useEffect(() => {
    if (typing) useYouTubeMusic.setState({ tab: 'search' })
  }, [typing])

  // 鍵盤收起的兩種情況要分清：
  // 1) 用戶按鍵盤自己的收起鍵——已輸入的字詞應變成結果頁留下來；
  // 2) 程式主動收起（選了結果、送出搜尋、切換分頁）——不要再多開一頁。
  // leaving 標記第二種情況；wasTyping 用來偵測「剛剛收起」這個邊緣。
  const leaving = useRef(false)
  const wasTyping = useRef(typing)
  useEffect(() => {
    const justClosed = wasTyping.current && !typing
    wasTyping.current = typing
    if (!justClosed) return
    const deliberate = leaving.current
    leaving.current = false
    const wanted = query.trim()
    if (deliberate || !wanted) return
    const stack = useYouTubeMusic.getState().views.search
    const top = stack[stack.length - 1]
    if (top?.kind === 'results' && top.query === wanted) return
    openView({ kind: 'results', query: wanted })
    // 只在鍵盤收起的一刻判斷，query 的其後變化不應觸發。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [typing])

  const stopTyping = () => {
    if (useKeyboard.getState().field?.id === SEARCH_FIELD) leaving.current = true
    useKeyboard.getState().detach(SEARCH_FIELD)
  }

  const search = (raw: string) => {
    const wanted = raw.trim()
    if (!wanted) return
    setQuery(wanted)
    stopTyping()
    remember(wanted)
    useYouTubeMusic.setState({ tab: 'search' })
    openView({ kind: 'results', query: wanted })
  }

  const go = (to: Tab) => {
    stopTyping()
    if (to === 'search' && tab !== 'search') setCameFrom(tab)
    openTab(to)
  }

  const closeSearch = () => {
    stopTyping()
    setQuery('')
    openTab(cameFrom)
  }

  const searching = tab === 'search'
  const stack = views[tab]
  // 首頁背景圖只在首頁根層、且沒有打字時出現，墊在頂欄與情緒標籤之後。
  const showBackdrop = Boolean(backdrop) && tab === 'home' && views.home.length === 0 && !typing

  return (
    <section className="app-panel ytm-app" aria-label={text.apps.youtubeMusic}>
      {showBackdrop && (
        <div className="ytm-backdrop" aria-hidden>
          <img key={backdrop} src={backdrop ?? undefined} alt="" draggable={false} />
        </div>
      )}

      <TopBar
        searching={searching}
        hasPages={stack.length > 0}
        query={query}
        account={account}
        signingIn={signingIn}
        onQuery={setQuery}
        onSubmit={() => search(query)}
        onBack={searching && !(stack.length && !typing) ? closeSearch : goBack}
        onOpenSearch={() => go('search')}
      />

      {/* 每個分頁的頁面層全部保留掛載，離開再回來時捲動位置與內容原封不動；
          打字建議是額外疊在最上的一層。 */}
      <div className="ytm-body">
        {EVERY_TAB.map((each) => (
          <TabLayers key={each} tab={each} shown={each === tab && !typing} onSearch={search} />
        ))}
        {typing && (
          <Layer shown opened={false}>
            <Typing query={query} onSearch={search} onFill={setQuery} onPicked={stopTyping} />
          </Layer>
        )}
      </div>

      {signingIn && <p className="ytm-signing-in">{words.finishOnPc}</p>}
      {/* 正在播放開啟時迷你播放器不重複出現；打字時兩者都讓位給鍵盤。 */}
      {!typing && !nowPlaying && <MiniPlayer />}
      {!typing && <BottomTabs tab={tab} onGo={go} />}

      <Toast />
      <SignInPrompt />
      <NowPlaying />
      <SongMenu />
    </section>
  )
}

/** 頂欄：左邊是返回或品牌，中間是搜尋欄（搜尋中）或留白，右邊是搜尋鈕與帳戶／登入。 */
function TopBar({
  searching,
  hasPages,
  query,
  account,
  signingIn,
  onQuery,
  onSubmit,
  onBack,
  onOpenSearch,
}: {
  searching: boolean
  hasPages: boolean
  query: string
  account: ReturnType<typeof useAccount>
  signingIn: boolean
  onQuery(query: string): void
  onSubmit(): void
  onBack(): void
  onOpenSearch(): void
}) {
  const words = useText().youtubeMusic
  // 搜尋分頁根層（或打字中）按返回是離開搜尋；其餘情況是退回上一頁。
  // 這個判斷由主畫面算好傳入（onBack），頂欄只負責呈現。
  const showBack = searching || hasPages
  return (
    <header className="ytm-top-bar">
      {showBack ? (
        <button type="button" className="ytm-round" aria-label={words.back} onClick={onBack}>
          <BackGlyph size={32} />
        </button>
      ) : (
        <span className="ytm-brand" aria-hidden>
          <MarkGlyph size={34} />
          <b>Music</b>
        </span>
      )}
      {searching ? (
        <div className="ytm-search">
          <TextField
            id={SEARCH_FIELD}
            value={query}
            onChange={onQuery}
            onSubmit={onSubmit}
            returnKind="search"
            hint={words.searchHint}
            label={words.tabs.search}
            icon={<SearchGlyph size={28} />}
          />
        </div>
      ) : (
        <span className="ytm-top-gap" />
      )}
      {!searching && (
        <button type="button" className="ytm-round" aria-label={words.tabs.search} onClick={onOpenSearch}>
          <SearchGlyph size={32} />
        </button>
      )}
      {account === 'out' && (
        <button type="button" className="ytm-pill outline" onClick={signIn} disabled={signingIn}>
          {words.signIn}
        </button>
      )}
      {account === 'in' && <Account />}
    </header>
  )
}

/** 底部分頁列：首頁、探索、資料庫；目前分頁圖示填滿並標示按下狀態。 */
function BottomTabs({ tab, onGo }: { tab: Tab; onGo(to: Tab): void }) {
  const words = useText().youtubeMusic
  return (
    <nav className="ytm-tabs">
      {TABS.map((each) => {
        const active = each === tab
        return (
          <button
            key={each}
            type="button"
            className={active ? 'ytm-tab on' : 'ytm-tab'}
            aria-pressed={active}
            onClick={() => onGo(each)}
          >
            <TabGlyph tab={each} filled={active} />
            <span>{words.tabs[each]}</span>
          </button>
        )
      })}
    </nav>
  )
}

function TabGlyph({ tab, filled }: { tab: Tab; filled: boolean }) {
  switch (tab) {
    case 'home':
      return <HomeGlyph size={30} filled={filled} />
    case 'explore':
      return <ExploreGlyph size={30} filled={filled} />
    default:
      return <LibraryGlyph size={30} filled={filled} />
  }
}

/** 一個分頁的全部層：根頁在底，之後每打開一頁疊一層，只有最上層可見。 */
function TabLayers({ tab, shown, onSearch }: { tab: Tab; shown: boolean; onSearch(query: string): void }) {
  const stack = useYouTubeMusic((state) => state.views[tab])
  const atRoot = stack.length === 0
  return (
    <>
      <Layer shown={shown && atRoot} opened={false}>
        <TabPage tab={tab} shown={shown && atRoot} onSearch={onSearch} />
      </Layer>
      {stack.map((view, index) => (
        <Layer key={view.id} shown={shown && index === stack.length - 1} opened>
          <Page view={view} />
        </Layer>
      ))}
    </>
  )
}

function TabPage({ tab, shown, onSearch }: { tab: Tab; shown: boolean; onSearch(query: string): void }) {
  switch (tab) {
    case 'home':
      return <Home shown={shown} />
    case 'explore':
      return <Explore />
    case 'library':
      return <Library shown={shown} />
    case 'search':
      return <Search onSearch={onSearch} />
  }
}

/**
 * 頁面層。新打開的頁面從側邊滑入（fresh）；之後再顯示（返回、切回分頁）
 * 只淡入，不重播滑入動畫；不在最上層時整層隱藏但保留掛載。
 */
function Layer({ shown, opened, children }: { shown: boolean; opened: boolean; children: ReactNode }) {
  const [fresh, setFresh] = useState(opened)
  const className = !shown ? 'ytm-layer away' : fresh ? 'ytm-layer fresh' : 'ytm-layer'
  return (
    <div className={className} onAnimationEnd={(event) => event.target === event.currentTarget && setFresh(false)}>
      {children}
    </div>
  )
}

/** 帳戶頭像（沒有頭像時用人物圖示）；按下展開選單，目前只有登出。 */
function Account() {
  const words = useText().youtubeMusic
  const avatar = useYouTubeMusic((state) => state.avatar)
  const [open, setOpen] = useState(false)
  return (
    <div className="ytm-account">
      <button
        type="button"
        className="ytm-me"
        aria-label={words.account}
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        {avatar ? <img src={avatar} alt="" draggable={false} /> : <PersonGlyph size={36} />}
      </button>
      {open && (
        <>
          <div className="ytm-menu-veil" onClick={() => setOpen(false)} />
          <div className="ytm-menu" role="menu">
            <button
              type="button"
              role="menuitem"
              onClick={() => {
                setOpen(false)
                signOut()
              }}
            >
              {words.signOut}
            </button>
          </div>
        </>
      )}
    </div>
  )
}

/** 短暫提示（例如已儲存至資料庫），浮在迷你播放器上方。 */
function Toast() {
  const toast = useYouTubeMusic((state) => state.toast)
  if (!toast) return null
  return (
    <p key={toast.id} className="ytm-toast" role="status">
      {toast.text}
    </p>
  )
}

/** 需要登入才能做的事（看資料庫、按讚、儲存）觸發的登入提示，蓋在整個應用上。 */
function SignInPrompt() {
  const words = useText().youtubeMusic
  const prompt = useYouTubeMusic((state) => state.prompt)
  if (!prompt) return null
  const close = () => useYouTubeMusic.setState({ prompt: null })
  return (
    <div className="ytm-prompt-veil" onClick={close}>
      <div className="ytm-prompt" role="dialog" aria-label={words.promptTitle} onClick={(e) => e.stopPropagation()}>
        <MarkGlyph size={56} />
        <h2>{words.promptTitle}</h2>
        <p>{words.promptFor[prompt]}</p>
        <div className="ytm-prompt-buttons">
          <button type="button" className="ytm-pill" onClick={close}>
            {words.notNow}
          </button>
          <button type="button" className="ytm-pill white" onClick={signIn}>
            {words.signIn}
          </button>
        </div>
      </div>
    </div>
  )
}
