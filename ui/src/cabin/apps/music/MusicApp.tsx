import { type CSSProperties, type ReactNode, type RefObject, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { useKeyboard } from '../../keyboard/store'
import { TextField } from '../../keyboard/TextField'
import { useText } from '../../state/text'
import {
  goBack,
  openTab,
  openView,
  showToast,
  signIn,
  signOut,
  type Tab,
  TABS,
  useAccount,
  useAppleMusic,
  useSongsEnd,
  useWebPlayer,
} from './appleMusic'
import {
  BackGlyph,
  CloseGlyph,
  HomeGlyph,
  LibraryGlyph,
  NewGlyph,
  PersonGlyph,
  RadioGlyph,
  SearchGlyph,
} from './glyphs'
import { type BarSizes, barLayout, framed } from './barLayout'
import { useOverCover } from './contrast'
import { MiniPlayer, NowPlaying } from './NowPlaying'
import { Home, Library, New, Page, Radio, Search, Typing } from './pages'
import './music.css'
import './appleMusic.css'

// 音樂 app 的外殼：頂部浮動分頁列、搜尋入口、帳戶與登入、底部的迷你播放器，
// 以及各分頁頁面的層疊管理。頁面內容本身在 pages.tsx，這裡只管「哪一頁在最上面」。

/** 搜尋欄在鍵盤系統裡的登記編號，用來判斷現在是不是正在打字搜尋。 */
const FIELD = 'apple-music-search'

type Words = ReturnType<typeof useText> extends { appleMusic: infer W } ? W : never
type DivRef = RefObject<HTMLDivElement | null>

/**
 * 主畫面。分頁列是浮在內容上的玻璃條：首頁、新推出、電台、資料庫四個分頁，
 * 搜尋是旁邊一個獨立圓鈕，按下後展開成輸入欄；每個分頁各自保留它打開過的頁面，
 * 切走再切回來仍停在原處。未登入時右邊是登入按鈕；底部迷你播放器按下去，
 * 正在播放畫面會蓋上來。
 */
export function MusicApp() {
  const text = useText()
  const tab = useAppleMusic((state) => state.tab)
  const views = useAppleMusic((state) => state.views)
  const account = useAccount()
  const signingIn = useAppleMusic((state) => state.signingIn)
  const [query, setQuery] = useState('')
  // 進入搜尋前停在哪個分頁，關閉搜尋時回到那裡。
  const [before, setBefore] = useState<Tab>('home')
  const typing = useKeyboard((state) => state.field?.id === FIELD)
  useWebPlayer()
  useSongsEnd()

  // 播放要求沒有得到確認時，出聲提示，不要靜靜地沒反應。
  const unplayed = useAppleMusic((state) => state.unplayed)
  useEffect(() => {
    if (unplayed > 0) showToast(text.appleMusic.cantPlay)
  }, [unplayed, text])

  // 在搜尋欄打字，本身就等於身處搜尋分頁。
  useEffect(() => {
    if (typing) useAppleMusic.setState({ tab: 'search' })
  }, [typing])

  // 鍵盤被玩家自己收起（按它的收起鍵）而欄裡有字時，把已顯示的結果留作一頁，
  // 就像按了搜尋一樣；若是 app 主動收起（選了結果、按了分頁或關閉），就不多做。
  const leaving = useRef(false)
  const wasTyping = useRef(typing)
  useEffect(() => {
    const putAway = wasTyping.current && !typing
    wasTyping.current = typing
    if (!putAway) return
    const deliberate = leaving.current
    leaving.current = false
    const wanted = query.trim()
    if (deliberate || !wanted) return
    const { views: now } = useAppleMusic.getState()
    const top = now.search[now.search.length - 1]
    if (top?.kind === 'results' && top.query === wanted) return
    openView({ kind: 'results', query: wanted })
    // 只在鍵盤收起那一刻判斷，其餘變化不觸發。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [typing])

  /** 主動收起鍵盤，並記下這是 app 的決定，免得上面的效果誤當玩家收起。 */
  const stopTyping = () => {
    if (useKeyboard.getState().field?.id === FIELD) leaving.current = true
    useKeyboard.getState().detach(FIELD)
  }
  /** 正式搜尋：去空白、收鍵盤、切到搜尋分頁並打開結果頁。 */
  const search = (wanted: string) => {
    const trimmed = wanted.trim()
    if (!trimmed) return
    setQuery(trimmed)
    stopTyping()
    useAppleMusic.setState({ tab: 'search' })
    openView({ kind: 'results', query: trimmed })
  }
  /** 切分頁；第一次走進搜尋時，先記下原本停留的分頁。 */
  const go = (to: Tab) => {
    stopTyping()
    if (to === 'search' && tab !== 'search') setBefore(tab)
    openTab(to)
  }
  /** 關閉搜尋：清空輸入，回到進來之前那個分頁。 */
  const closeSearch = () => {
    stopTyping()
    setQuery('')
    openTab(before)
  }

  const searching = tab === 'search'
  const barRef = useRef<HTMLDivElement>(null)
  const startRef = useRef<HTMLDivElement>(null)
  const endRef = useRef<HTMLDivElement>(null)
  const tabsRef = useRef<HTMLDivElement>(null)
  const tabBarRef = useRef<HTMLDivElement>(null)
  // 分頁列壓在藝人封面圖上時，選中分頁的底色要壓暗，文字才看得清。
  const overCover = useOverCover(tabBarRef, !searching)
  const bar = useBar({ bar: barRef, start: startRef, end: endRef, tabs: tabsRef }, searching)
  const pages = views[tab]
  const words = text.appleMusic
  // 搜尋不算分頁列裡的一格，它有自己那個圓鈕；未登入時分頁照樣齊全，
  // 首頁與資料庫會自己顯示登入邀請。
  const tabs = TABS.filter((each) => each !== 'search')

  return (
    <>
      <section className="app-panel am-app" aria-label={text.apps.music}>
        <div ref={barRef} className={bar.ready ? 'am-bar ready' : 'am-bar'}>
          <div ref={startRef} className="am-bar-side">
            {pages.length > 0 && !typing && (
              <button type="button" className="am-round glass" aria-label={words.back} onClick={goBack}>
                <BackGlyph size={34} />
              </button>
            )}
          </div>
          {/* 搜尋時分頁列收成一個關閉鈕，輸入欄佔用它騰出的位置。 */}
          <nav className={searching ? 'am-tabs searching' : 'am-tabs'}>
            <div className="am-bar-shadow" style={shadowOf(bar.tabs)} />
            <div className="am-bar-shadow" style={shadowOf(bar.search)} />
            <div
              ref={tabBarRef}
              className={overCover ? 'am-tab-bar glass over-cover' : 'am-tab-bar glass'}
              style={bar.tabs}
            >
              <div ref={tabsRef} className="am-tab-list" aria-hidden={searching}>
                {tabs.map((each) => (
                  <TabButton
                    key={each}
                    tab={each}
                    words={words}
                    chosen={each === tab}
                    lit={each === tab && !typing}
                    searching={searching}
                    onGo={go}
                  />
                ))}
              </div>
              <button
                type="button"
                className="am-close-search"
                aria-label={words.close}
                aria-hidden={!searching}
                tabIndex={searching ? undefined : -1}
                onClick={closeSearch}
              >
                <CloseGlyph size={30} />
              </button>
            </div>
            <SearchSlot
              searching={searching}
              style={bar.search}
              query={query}
              words={words}
              onQuery={setQuery}
              onSubmit={() => search(query)}
              onOpen={() => go('search')}
            />
          </nav>
          <div ref={endRef} className="am-bar-side end">
            {account === 'out' && (
              <button type="button" className="am-sign-in glass" onClick={signIn} disabled={signingIn}>
                {words.signIn}
              </button>
            )}
            {account === 'in' && !typing && <Account />}
          </div>
        </div>
        {/* 每一層都原封不動留著：切走的分頁、返回過的頁面，回來時連捲動位置都在。
            順序是各分頁自己的頁、疊在上面的頁，最後是打字中的即時結果。 */}
        <div className="am-body">
          {TABS.map((each) => (
            <TabLayers key={each} tab={each} shown={each === tab && !typing} />
          ))}
          {typing && (
            <Layer shown={true} opened={false}>
              <Typing query={query} onPicked={stopTyping} />
            </Layer>
          )}
        </div>
        {/* 內容捲到邊緣時的模糊帶，壓在頁面之上、浮動元件之下。 */}
        <div className="scroll-edge" />
        <div className="scroll-edge end" />
        {signingIn && (
          <p className="am-signing-in glass">
            <span>{words.finishOnPc}</span>
          </p>
        )}
        {/* 底部浮動的東西要為鍵盤讓路。 */}
        <MiniPlayer aside={typing} />
        {!typing && <Toast />}
        <SignInPrompt />
      </section>
      <NowPlaying />
    </>
  )
}

/** 分頁列裡的一格：圖示在上、名稱在下，選中而且沒有在打字時才亮起。 */
function TabButton({
  tab,
  words,
  chosen,
  lit,
  searching,
  onGo,
}: {
  tab: Tab
  words: Words
  chosen: boolean
  lit: boolean
  searching: boolean
  onGo(to: Tab): void
}) {
  return (
    <button
      type="button"
      className={lit ? 'am-tab on' : 'am-tab'}
      aria-pressed={chosen}
      tabIndex={searching ? -1 : undefined}
      onClick={() => onGo(tab)}
    >
      <TabGlyph tab={tab} on={lit} />
      <span>{words.tabs[tab]}</span>
    </button>
  )
}

/** 搜尋那一格：平時是圓鈕，搜尋時換成輸入欄，兩者共用同一塊玻璃的位置。 */
function SearchSlot({
  searching,
  style,
  query,
  words,
  onQuery,
  onSubmit,
  onOpen,
}: {
  searching: boolean
  style: CSSProperties | undefined
  query: string
  words: Words
  onQuery(value: string): void
  onSubmit(): void
  onOpen(): void
}) {
  return (
    <div className={searching ? 'am-search glass open' : 'am-search glass'} style={style}>
      {searching ? (
        <TextField
          id={FIELD}
          value={query}
          onChange={onQuery}
          onSubmit={onSubmit}
          returnKind="search"
          hint={words.searchHint}
          label={words.tabs.search}
          icon={<SearchGlyph size={30} />}
        />
      ) : (
        <button type="button" className="am-search-button" aria-label={words.tabs.search} onClick={onOpen}>
          <SearchGlyph size={32} />
        </button>
      )}
    </div>
  )
}

/**
 * 量度分頁列各部分的闊度，再算出分頁條與搜尋欄各自該放的位置。
 * 兩者都以完整尺寸排版，再靠平移與裁切呈現當前狀態，轉換才會順滑；
 * 量好之前不定位（ready 為假），免得它們由無處飛入。
 */
function useBar(parts: Record<'bar' | 'start' | 'end' | 'tabs', DivRef>, searching: boolean) {
  const [sizes, setSizes] = useState<BarSizes | null>(null)
  const [ready, setReady] = useState(false)
  useLayoutEffect(() => {
    const { bar, start, end, tabs } = parts
    if (!bar.current || !start.current || !end.current || !tabs.current) return
    const measure = () =>
      setSizes({
        bar: bar.current?.clientWidth ?? 0,
        start: start.current?.offsetWidth ?? 0,
        end: end.current?.offsetWidth ?? 0,
        tabs: tabs.current?.offsetWidth ?? 0,
        // 圓鈕直徑等於列高；矮螢幕的列較矮，圓鈕跟著縮小。
        circle: bar.current?.offsetHeight || undefined,
      })
    measure()
    const observer = new ResizeObserver(measure)
    for (const part of [bar.current, start.current, end.current, tabs.current]) observer.observe(part)
    // 等第一個位置落定才容許移動動畫，之後的變化才平滑過渡。
    const timer = setTimeout(() => setReady(true), 80)
    return () => {
      observer.disconnect()
      clearTimeout(timer)
    }
    // 傳入的是元件自己的 ref，整個生命週期都不會換。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])
  if (!sizes) return { ready, tabs: undefined, search: undefined }
  // 分頁條以未搜尋的完整闊度排版，搜尋欄以展開的完整闊度排版，
  // 再各自滑到並裁到現在應該露出的樣子。
  const closed = barLayout(sizes, false)
  const open = barLayout(sizes, true)
  const now = searching ? open : closed
  return {
    ready,
    tabs: frameStyle(framed(closed.tabs, now.tabs)),
    search: frameStyle(framed(open.search, now.search)),
  }
}

/** 把算好的位置變成樣式：左距、闊度、平移，以及右邊裁走多少。 */
function frameStyle(frame: ReturnType<typeof framed>): CSSProperties {
  return {
    left: frame.left,
    width: frame.width,
    transform: `translateX(${frame.shift}px)`,
    clipPath: `inset(0 ${frame.cut}px 0 0 round calc(var(--am-bar) / 2))`,
    // 玻璃的邊緣與透鏡效果要跟著裁切走，經變數告訴樣式表。
    '--lg-cut': `${frame.cut}px`,
  } as CSSProperties
}

/** 玻璃條的影子：位置與本體相同，但不帶裁切，否則影子會被一併裁掉。 */
function shadowOf(glass: CSSProperties | undefined): CSSProperties | undefined {
  if (!glass) return undefined
  const { clipPath: _clip, ...placed } = glass
  return placed
}

/** 每個分頁的圖示；只有首頁與新推出有「選中時填滿」的分別。 */
const TAB_GLYPHS: Record<Tab, (on: boolean) => ReactNode> = {
  home: (on) => <HomeGlyph size={30} on={on} />,
  new: (on) => <NewGlyph size={30} on={on} />,
  radio: () => <RadioGlyph size={30} />,
  library: () => <LibraryGlyph size={30} />,
  search: () => <SearchGlyph size={30} />,
}

function TabGlyph({ tab, on }: { tab: Tab; on: boolean }) {
  return <>{TAB_GLYPHS[tab](on)}</>
}

/** 一個分頁的全部層：它自己的頁在底，之後打開的頁逐層疊上，只有最頂一層露面。 */
function TabLayers({ tab, shown }: { tab: Tab; shown: boolean }) {
  const views = useAppleMusic((state) => state.views[tab])
  const top = views.length - 1
  return (
    <>
      <Layer shown={shown && views.length === 0} opened={false}>
        <TabPage tab={tab} shown={shown && views.length === 0} />
      </Layer>
      {views.map((view, index) => (
        <Layer key={view.id} shown={shown && index === top} opened={true}>
          <Page view={view} shown={shown && index === top} />
        </Layer>
      ))}
    </>
  )
}

/** 分頁自己的頁；只有首頁與資料庫需要知道自己是否正在露面（回來時要刷新）。 */
const TAB_PAGES: Record<Tab, (shown: boolean) => ReactNode> = {
  home: (shown) => <Home shown={shown} />,
  new: () => <New />,
  radio: () => <Radio />,
  library: (shown) => <Library shown={shown} />,
  search: () => <Search />,
}

function TabPage({ tab, shown }: { tab: Tab; shown: boolean }) {
  return <>{TAB_PAGES[tab](shown)}</>
}

/**
 * 一層頁面。剛打開的頁由側邊滑入，表示向前走；重新露面的頁（返回或切回分頁）
 * 只淡入，因為它一直都在原地。動畫完結後就不再當它是新頁。
 */
function Layer({ shown, opened, children }: { shown: boolean; opened: boolean; children: ReactNode }) {
  const [fresh, setFresh] = useState(opened)
  const className = !shown ? 'am-layer away' : fresh ? 'am-layer fresh' : 'am-layer'
  return (
    <div className={className} onAnimationEnd={(event) => event.target === event.currentTarget && setFresh(false)}>
      {children}
    </div>
  )
}

/** 右上角的帳戶圓鈕：有頭像顯示頭像，沒有就畫一個人形；選單裡只有登出。 */
function Account() {
  const text = useText()
  const avatar = useAppleMusic((state) => state.avatar)
  const [menu, setMenu] = useState(false)
  const signOutAndClose = () => {
    setMenu(false)
    signOut()
  }
  return (
    <div className="am-account">
      <button
        type="button"
        className="am-me glass"
        aria-label={text.appleMusic.account}
        aria-expanded={menu}
        onClick={() => setMenu(!menu)}
      >
        {avatar ? <img src={avatar} alt="" draggable={false} /> : <PersonGlyph size={34} />}
      </button>
      {menu && (
        <div className="am-menu" role="menu">
          <button type="button" role="menuitem" onClick={signOutAndClose}>
            {text.appleMusic.signOut}
          </button>
        </div>
      )}
    </div>
  )
}

/** 短暫提示（例如已加入資料庫），浮在迷你播放器上方，出現一會就消失。 */
function Toast() {
  const toast = useAppleMusic((state) => state.toast)
  if (!toast) return null
  return (
    <p key={toast.id} className="am-toast glass" role="status">
      {/* 文字自成一部分，進出時跟著玻璃一起淡入淡出。 */}
      <span>{toast.text}</span>
    </p>
  )
}

/** 需要先登入才能做的事（收藏、加入資料庫）被按時，彈出的邀請登入對話框。 */
function SignInPrompt() {
  const text = useText()
  const prompt = useAppleMusic((state) => state.prompt)
  if (!prompt) return null
  const words = text.appleMusic
  const close = () => useAppleMusic.setState({ prompt: null })
  return (
    <div className="am-prompt-veil" onClick={close}>
      <div
        className="am-prompt"
        role="dialog"
        aria-label={words.promptTitle}
        onClick={(event) => event.stopPropagation()}
      >
        <h2>{words.promptTitle}</h2>
        <p>{words.promptFor[prompt]}</p>
        <div className="am-prompt-buttons">
          <button type="button" className="am-pill" onClick={close}>
            {words.notNow}
          </button>
          <button type="button" className="am-pill key" onClick={signIn}>
            {words.signIn}
          </button>
        </div>
      </div>
    </div>
  )
}
