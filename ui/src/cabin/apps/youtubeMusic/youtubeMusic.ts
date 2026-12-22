// YouTube Music 車機應用的狀態層。
//
// 真正播放與回答問題的是主機在隱藏 WebView 裏跑的 YouTube Music 網頁播放器；
// 本檔只負責三件事：保存畫面要顯示的狀態、把操作指令送往主機、接收主機
// 回報後跟隨它。按下歌曲時先樂觀顯示「正在播」，等主機回報再以回報為準，
// 這樣駕駛室裏的操作才不會有等待感。沒有主機的一般瀏覽器環境則改由
// preview.ts 的虛構資料回答與播放，介面行為保持一致。
//
// 持久化只保留登入狀態、帳戶頭像與搜尋紀錄：前兩者讓應用一開啟便能顯示
// 上次的帳戶樣貌（主機回報後即取代），搜尋紀錄則像官方應用一樣留下來。
// 其餘狀態（佇列、喜歡、已儲存、導航堆疊等）只活在本次工作階段。

import { useEffect, useMemo, useState } from 'react'
import { create } from 'zustand'
import { createJSONStorage, persist } from 'zustand/middleware'
import {
  type YouTubeMusicAnswers,
  type YouTubeMusicBrowse,
  type YouTubeMusicCommand,
  type YouTubeMusicItem,
  type YouTubeMusicPlayback,
  type YouTubeMusicQuestion,
  type YouTubeMusicRating,
  type YouTubeMusicRepeat,
  type YouTubeMusicShelf,
  type YouTubeMusicTrack,
  type YouTubeMusicWatch,
  isInHost,
  postToHost,
} from '../../../shared/host'
import type { MediaSource } from '../../../shared/media'
import { createAsking } from '../asking'
import { positionOf, type Timed } from '../music/time'
import { keptAccount } from '../youtube/account'
import type { Hole } from '../youtube/youtube'
import { previewAnswer, previewPlay } from './preview'

export { positionOf } from '../music/time'
export type {
  YouTubeMusicArtist,
  YouTubeMusicChip,
  YouTubeMusicCollection,
  YouTubeMusicItem,
  YouTubeMusicPage,
  YouTubeMusicResults,
  YouTubeMusicSection,
  YouTubeMusicShelf,
  YouTubeMusicTrack,
} from '../../../shared/host'

// ---------------------------------------------------------------------------
// 對外型別
// ---------------------------------------------------------------------------

export type Question = YouTubeMusicQuestion
export type Answers = YouTubeMusicAnswers
export type Repeat = YouTubeMusicRepeat

export type Tab = 'home' | 'explore' | 'library' | 'search'

/** 底欄的分頁次序（搜尋入口在頂欄，不列入底欄）。 */
export const TABS: readonly Tab[] = ['home', 'explore', 'library']

/**
 * 疊在分頁自身頁面之上的子頁面。帶著被按下的項目本身，令頁面內容未到
 * 之前也能先顯示標題與封面。
 */
export type View =
  | { id: number; kind: 'collection'; item: YouTubeMusicItem }
  | { id: number; kind: 'artist'; item: YouTubeMusicItem }
  | { id: number; kind: 'browse'; title: string; page: YouTubeMusicBrowse; color?: string }
  | { id: number; kind: 'results'; query: string }
  | { id: number; kind: 'library'; shelf: YouTubeMusicShelf }

/**
 * 正在播放的完整快照：歌曲、播放進度（沿用 Timed 的計時欄位）、隨機與
 * 重複模式、音量、歌曲／影片切換、佇列及其起點與目前位置、播放來源、
 * 是否在播廣告，以及最近一次換歌的方向（供封面滑動動畫決定方向）。
 */
export interface Playback extends Timed {
  track: YouTubeMusicTrack
  shuffle: boolean
  repeat: Repeat
  volume: number | null
  video: boolean
  queue: YouTubeMusicItem[]
  start: number
  index: number
  from: string
  ad: boolean
  direction: 1 | -1
}

/** 登入提示出現的原因：看音樂庫、喜歡歌曲、儲存至音樂庫。 */
export type Prompt = 'library' | 'like' | 'save'

/** 「正在播放」頁上拉起的面板：佇列、歌詞、相關內容。 */
export type Panel = 'upNext' | 'lyrics' | 'related'

interface YouTubeMusicState {
  /** 網頁播放器是否已登入（主機回報；未知道前為 null）。 */
  signedIn: boolean | null
  playing: boolean | null
  signingIn: boolean
  /** 帳戶頭像（Google 的圖片），只作顯示，並與登入狀態一併保留。 */
  avatar: string | null

  tab: Tab
  /** 每個分頁各自的子頁堆疊，最後一項為正在顯示的一頁；切換分頁不丟失位置。 */
  views: Record<Tab, View[]>
  /** 首頁已選的心情分類參數；null 代表未篩選的完整首頁。 */
  chip: string | null
  /** 「正在播放」是否開啟，以及其上拉起的面板（沒有則為 null）。 */
  nowPlaying: boolean
  panel: Panel | null
  /** 某首歌的「⋮」選單是否開啟；開啟時保存該項目。 */
  menu: YouTubeMusicItem | null
  /** 首頁頂部的背景圖（隨心情分類而變，由首頁答案提供）。 */
  backdrop: string | null
  playback: Playback | null
  /** 本次工作階段內改過的喜歡狀態，以影片 id 為鍵；其餘以主機回報為準。 */
  likes: Record<string, YouTubeMusicRating>
  /** 本次工作階段內儲存／移除音樂庫的結果，以播放清單 id 為鍵。 */
  saved: Record<string, boolean>
  toast: { text: string; id: number } | null
  /** 搜尋紀錄，最新在前，會持久化保留。 */
  searches: string[]
  prompt: Prompt | null
  /** 要求播放卻未獲主機確認的次數；每次都會令畫面顯示無法播放。 */
  unplayed: number
  /**
   * 音樂影片畫面要透出頁面的位置（「正在播放」的影片面），以 CarPlay
   * 區域像素計；外殼據此在該處開孔。
   */
  hole: Hole | null
}

// ---------------------------------------------------------------------------
// Store 與持久化
// ---------------------------------------------------------------------------

const SEARCHES_KEPT = 12
const emptyViews = (): Record<Tab, View[]> => ({ home: [], explore: [], library: [], search: [] })

/** 從持久化資料裏挑出可信的搜尋紀錄：只留合理長度的字串，數量封頂。 */
function soundSearches(stored: unknown): string[] {
  if (!Array.isArray(stored)) return []
  return stored.filter((entry) => typeof entry === 'string' && entry.length <= 200).slice(0, SEARCHES_KEPT)
}

function initialState(): YouTubeMusicState {
  return {
    // 一般瀏覽器沒有主機可回報，預覽環境直接以未登入開始。
    signedIn: isInHost() ? null : false,
    playing: null,
    signingIn: false,
    avatar: null,
    tab: 'home',
    views: emptyViews(),
    chip: null,
    nowPlaying: false,
    panel: null,
    menu: null,
    backdrop: null,
    playback: null,
    likes: {},
    saved: {},
    toast: null,
    searches: [],
    prompt: null,
    unplayed: 0,
    hole: null,
  }
}

export const useYouTubeMusic = create<YouTubeMusicState>()(
  persist(initialState, {
    name: 'yestplay.youtubeMusic',
    version: 1,
    storage: createJSONStorage(() => localStorage),
    // 只保留登入狀態、頭像與搜尋紀錄，其餘一律不落盤。
    partialize: (state) => ({ signedIn: state.signedIn, avatar: state.avatar, searches: state.searches }),
    // 舊版本留下或被改過的資料只取形狀正確的部分；帳戶資料另經 keptAccount 驗證。
    merge: (stored, current) => {
      const kept = (stored ?? {}) as Partial<YouTubeMusicState>
      const account = isInHost() ? keptAccount({ signedIn: kept.signedIn, avatar: kept.avatar }) : null
      return {
        ...current,
        ...(account ? { signedIn: account.signedIn, avatar: account.avatar } : {}),
        searches: soundSearches(kept.searches),
      }
    },
  }),
)

/** 把一條 YouTube Music 指令送往主機。 */
export function youtubeMusic(command: YouTubeMusicCommand): void {
  postToHost({ type: 'youtubeMusic', command })
}

// ---------------------------------------------------------------------------
// 向主機提問（首頁、探索、搜尋、專輯歌曲等）
// ---------------------------------------------------------------------------

// 提問通道的接線：主機環境經指令送出並以 id 對回答案；預覽環境由
// previewAnswer 直接回答。答案在本次工作階段內會被記住，翻回同一頁
// 不必重問（asking.ts 負責快取與去重）。
const asking = createAsking<Question, Answers>(
  (id, question) => youtubeMusic({ action: 'ask', id, question }),
  previewAnswer,
  isInHost,
)
export const ask = asking.ask
export const useAsked = asking.useAsked
/** 主機送回的答案（youtubeMusicAnswer），以提問時的 id 對應。 */
export const receiveAnswer = asking.receive

/**
 * 頁面被「再次顯示」的次數：被子頁蓋住後再露出、或離開分頁再回來，
 * 都算一次。供頁面判斷是否需要重新整理內容。
 */
export function useShownAgain(shown: boolean): number {
  const [times, setTimes] = useState(0)
  const [wasShown, setWasShown] = useState(shown)
  if (shown !== wasShown) {
    setWasShown(shown)
    if (shown) setTimes(times + 1)
  }
  return times
}

// ---------------------------------------------------------------------------
// 帳戶
// ---------------------------------------------------------------------------

/** 等網頁播放器回報登入狀態的上限；逾時便先以未登入顯示。 */
const ACCOUNT_WAIT_MS = 8000

/**
 * 登入狀態的三態：已登入、未登入、尚不知道（播放器啟動中且無保留值）。
 * 最遲在 ACCOUNT_WAIT_MS 後便會有結論，逾時視為未登入。
 */
export function useAccount(): 'in' | 'out' | 'unknown' {
  const signedIn = useYouTubeMusic((state) => state.signedIn)
  const [waitedLongEnough, setWaitedLongEnough] = useState(false)
  useEffect(() => {
    if (signedIn !== null) return
    const timer = setTimeout(() => setWaitedLongEnough(true), ACCOUNT_WAIT_MS)
    return () => clearTimeout(timer)
  }, [signedIn])
  if (signedIn === null) return waitedLongEnough ? 'out' : 'unknown'
  return signedIn ? 'in' : 'out'
}

/** 預覽環境模擬在電腦上完成登入所需的時間。 */
const PREVIEW_SIGN_IN_MS = 1800

/** 開啟 Google 登入（與 YouTube 共用），視窗出現在電腦桌面。 */
export function signIn(): void {
  useYouTubeMusic.setState({ prompt: null })
  if (isInHost()) {
    youtubeMusic({ action: 'signIn' })
    return
  }
  useYouTubeMusic.setState({ signingIn: true })
  setTimeout(() => useYouTubeMusic.setState({ signingIn: false, signedIn: true }), PREVIEW_SIGN_IN_MS)
}

/** 登出（YouTube 一併登出，兩者共用同一登入）。 */
export function signOut(): void {
  if (isInHost()) youtubeMusic({ action: 'signOut' })
  useYouTubeMusic.setState({ signedIn: false, avatar: null })
}

/** 已登入便放行；未登入則彈出對應原因的登入提示並攔下操作。 */
function requireSignIn(prompt: Prompt): boolean {
  if (useYouTubeMusic.getState().signedIn) return true
  useYouTubeMusic.setState({ prompt })
  return false
}

/** 接收主機對網頁播放器狀態的回報（youtubeMusic 訊息）。 */
export function receiveState(message: {
  signedIn: boolean | null
  playing: boolean | null
  signingIn: boolean
  avatar: string | null
}): void {
  const before = useYouTubeMusic.getState()
  const accountPatch: Partial<YouTubeMusicState> =
    message.signedIn === null
      ? // 播放器未運行：保留上次的登入狀態不動。
        {}
      : {
          signedIn: message.signedIn,
          // 頭像通常比登入狀態遲一步到；未到之前先留著保留的舊頭像，
          // 但若之前未登入便沒有舊頭像可留。登出則即時清走。
          avatar: message.signedIn ? (message.avatar ?? (before.signedIn ? before.avatar : null)) : null,
        }
  useYouTubeMusic.setState({ playing: message.playing, signingIn: message.signingIn, ...accountPatch })
}

// 登入狀態真正改變（登入或登出）時，舊帳戶的東西一概不留：答案快取
// 清空重問，播放、喜歡、已儲存、導航堆疊與心情分類全部重置；登出後
// 若正停在音樂庫分頁，便退回首頁。
useYouTubeMusic.subscribe((state, before) => {
  const changed = state.signedIn !== before.signedIn && before.signedIn !== null && state.signedIn !== null
  if (!changed) return
  asking.clear()
  useYouTubeMusic.setState({
    playback: null,
    nowPlaying: false,
    likes: {},
    saved: {},
    views: emptyViews(),
    chip: null,
    tab: state.tab === 'library' && !state.signedIn ? 'home' : state.tab,
  })
})

// ---------------------------------------------------------------------------
// 導航與搜尋記憶
// ---------------------------------------------------------------------------

let nextViewId = 1

/** 切換分頁；在已身處的分頁再按一次，便退回該分頁自己的頁面。 */
export function openTab(tab: Tab): void {
  const { tab: current, views } = useYouTubeMusic.getState()
  if (current === tab) useYouTubeMusic.setState({ views: { ...views, [tab]: [] } })
  else useYouTubeMusic.setState({ tab })
}

type WithoutId<T> = T extends unknown ? Omit<T, 'id'> : never

/** 在目前分頁的堆疊上推入一頁，並收起「正在播放」。 */
export function openView(view: WithoutId<View>): void {
  const { tab, views } = useYouTubeMusic.getState()
  useYouTubeMusic.setState({
    views: { ...views, [tab]: [...views[tab], { ...view, id: nextViewId++ } as View] },
    nowPlaying: false,
  })
}

/** 退回上一頁：彈出目前分頁堆疊的最後一頁。 */
export function goBack(): void {
  const { tab, views } = useYouTubeMusic.getState()
  useYouTubeMusic.setState({ views: { ...views, [tab]: views[tab].slice(0, -1) } })
}

/** 按下卡片或列表行：歌曲、影片、集數直接播放，其餘打開對應頁面。 */
export function openItem(item: YouTubeMusicItem): void {
  if (item.kind === 'song' || item.kind === 'video' || item.kind === 'episode') {
    play(item)
    return
  }
  if (!item.browse) {
    // 沒有頁面可去的項目（例如心情分類）若帶播放資訊便直接播。
    if (item.play) play(item)
    return
  }
  switch (item.kind) {
    case 'album':
    case 'playlist':
      openView({ kind: 'collection', item })
      break
    case 'artist':
    case 'channel':
      openView({ kind: 'artist', item })
      break
    default:
      openView({ kind: 'browse', title: item.title, page: item.browse, color: item.color })
  }
}

/** 以頁面 id 打開專輯或藝人頁（例如從歌曲跳去它的專輯／藝人）。 */
export function openPage(kind: 'album' | 'artist', page: YouTubeMusicBrowse, title: string): void {
  const item: YouTubeMusicItem = { kind, title, subtitle: '', browse: page }
  openView(kind === 'album' ? { kind: 'collection', item } : { kind: 'artist', item })
}

/** 記住一次搜尋：去空白、去重、最新排前，數量封頂。 */
export function remember(query: string): void {
  const trimmed = query.trim()
  if (!trimmed) return
  const rest = useYouTubeMusic.getState().searches.filter((entry) => entry !== trimmed)
  useYouTubeMusic.setState({ searches: [trimmed, ...rest].slice(0, SEARCHES_KEPT) })
}

/** 從搜尋紀錄移除一項。 */
export function forget(query: string): void {
  useYouTubeMusic.setState({ searches: useYouTubeMusic.getState().searches.filter((entry) => entry !== query) })
}

// ---------------------------------------------------------------------------
// 播放狀態的樂觀更新工具
// ---------------------------------------------------------------------------

/** 就地修改播放快照的一部分；沒有正在播放的東西時甚麼都不做。 */
function patchPlayback(patch: Partial<Playback>): void {
  const playback = useYouTubeMusic.getState().playback
  if (playback) useYouTubeMusic.setState({ playback: { ...playback, ...patch } })
}

/** 把進度凍結在這一刻（暫停、載入中、跳轉前用）。 */
function frozenAt(playback: Playback, now: number): Pick<Playback, 'position' | 'at'> {
  return { position: positionOf(playback, now), at: now }
}

/** 「3:08」這類長度字串換算成秒；無法辨認時回傳 0。 */
export function secondsOf(length: string | undefined): number {
  const parts = (length ?? '').split(':').map(Number)
  if (!parts.every((part) => Number.isFinite(part))) return 0
  return parts.reduce((total, part) => total * 60 + part, 0)
}

/**
 * 由卡片或列表行拼出一首歌的顯示資料，供主機確認播放之前先行顯示。
 * 副標題的第一段是藝人名；喜歡狀態與是否有影片此時未知，先取預設。
 */
export function trackOf(item: YouTubeMusicItem): YouTubeMusicTrack {
  return {
    video: item.video ?? item.play?.video ?? '',
    title: item.title,
    artists: item.subtitle.split(' • ')[0] ?? '',
    ...(item.artist ? { artist: item.artist } : {}),
    album: '',
    ...(item.album ? { albumPage: item.album } : {}),
    ...(item.image ? { image: item.image } : {}),
    duration: secondsOf(item.duration),
    kind: item.kind,
    like: 'none',
    hasVideo: false,
  }
}

/**
 * 組裝一份新的播放快照：未有特別交代的欄位沿用上一份快照（隨機、重複、
 * 音量、影片切換等偏好不因換歌而重置），再沒有便用預設值。
 */
function freshPlayback(base: Partial<Playback> & Pick<Playback, 'track'>): Playback {
  const before = useYouTubeMusic.getState().playback
  return {
    playing: true,
    loading: false,
    position: 0,
    at: performance.now(),
    duration: base.track.duration,
    shuffle: before?.shuffle ?? false,
    repeat: before?.repeat ?? 'off',
    volume: before?.volume ?? null,
    video: before?.video ?? false,
    queue: [],
    start: 0,
    index: 0,
    from: '',
    ad: false,
    direction: 1,
    ...base,
  }
}

// ---------------------------------------------------------------------------
// 播放操作
// ---------------------------------------------------------------------------

/**
 * 按 watch 的指示播放，並即時顯示 shown 那首歌（被按下的歌，或清單的
 * 第一首）。shown 為 null 時沿用目前顯示的歌；連目前的歌也沒有便只
 * 送指令、不造快照，等主機回報。
 */
export function playWatch(watch: YouTubeMusicWatch, shown: YouTubeMusicTrack | null): void {
  if (!isInHost()) {
    const queued = previewPlay(watch)
    if (queued) startPreview(queued.items, queued.index, queued.from)
    return
  }
  youtubeMusic({ action: 'play', watch })
  expectPlaying()
  const track = shown ?? useYouTubeMusic.getState().playback?.track
  if (!track) return
  useYouTubeMusic.setState({ playback: freshPlayback({ track, loading: true }) })
}

/** 按下一個項目播放：歌曲類先顯示自己，清單類沿用目前顯示。 */
export function play(item: YouTubeMusicItem): void {
  if (!item.play) return
  const isSong = item.kind === 'song' || item.kind === 'video' || item.kind === 'episode'
  playWatch(item.play, isSong ? trackOf(item) : null)
}

/** 播放／暫停切換，畫面即時跟隨。 */
export function playOrPause(): void {
  const playback = useYouTubeMusic.getState().playback
  if (!playback) return
  if (isInHost()) {
    youtubeMusic({ action: playback.playing ? 'pause' : 'play' })
    // 主動暫停便不再等「開始播放」的確認。
    if (playback.playing) stopExpecting()
  }
  const now = performance.now()
  patchPlayback({ playing: !playback.playing, ...frozenAt(playback, now) })
}

/** 最近一次跳歌的方向與時刻，用來決定換歌時封面往哪邊滑。 */
let lastSkip: { direction: 1 | -1; at: number } | null = null

/**
 * 下一首或上一首。上一首若已播過開頭數秒，實際是回到本曲開頭，畫面
 * 直接歸零不等待；否則先凍結進度並顯示載入，等主機回報新歌。
 */
export function skip(direction: 1 | -1): void {
  const playback = useYouTubeMusic.getState().playback
  if (!playback) return
  if (!isInHost()) {
    previewSkip(direction)
    return
  }
  const now = performance.now()
  lastSkip = { direction, at: now }
  youtubeMusic({ action: direction === 1 ? 'next' : 'previous' })
  if (direction === -1 && positionOf(playback, now) > 3) patchPlayback({ position: 0, at: now })
  else if (playback.playing) patchPlayback({ loading: true, ...frozenAt(playback, now) })
}

/** 按下佇列中的一首（以整個佇列的位置計）直接跳去播它。 */
export function jumpTo(index: number): void {
  const playback = useYouTubeMusic.getState().playback
  const song = playback?.queue[index - playback.start]
  if (!playback || !song) return
  if (!isInHost()) {
    startPreview(playback.queue, index - playback.start, playback.from)
    return
  }
  youtubeMusic({ action: 'jump', index })
  patchPlayback({
    track: trackOf(song),
    index,
    playing: true,
    loading: true,
    position: 0,
    at: performance.now(),
    duration: secondsOf(song.duration),
    direction: index < playback.index ? -1 : 1,
  })
}

/** 跳到指定秒數（負數當作開頭）。 */
export function seek(seconds: number): void {
  const target = Math.max(0, seconds)
  if (isInHost()) youtubeMusic({ action: 'seek', seconds: target })
  patchPlayback({ position: target, at: performance.now() })
}

// ---------------------------------------------------------------------------
// 音量
// ---------------------------------------------------------------------------

/**
 * 上次在此設定的音量保存在這裏。網頁播放器本應自己記住，但實測它每次
 * 都以全音量開始，所以改由車機保存、播放器就緒後再交還（見
 * receivePlayback 與 useWebPlayer）。
 */
const VOLUME_KEY = 'yestplay.youtubeMusic.volume'

/** 讀回保存的音量（0 至 1）；沒有或讀不到時回傳 null。 */
function keptVolume(): number | null {
  try {
    const raw = localStorage.getItem(VOLUME_KEY)
    const value = raw === null ? NaN : Number(raw)
    return Number.isFinite(value) ? Math.min(1, Math.max(0, value)) : null
  } catch {
    return null
  }
}

/** 保存的音量是否仍待交還給剛啟動的網頁播放器。 */
let volumeToGiveBack = false
/** 上次把音量送往主機的時刻，用來節流拖動時的連續更新。 */
let volumeSentAt = 0

/**
 * 設定音量（0 至 1）：畫面即時顯示並保存下來；送往主機時節流至約每
 * 120 毫秒一次，但拖動結束（done）的一次必定送出。
 */
export function setVolume(share: number, done = false): void {
  const volume = Math.min(1, Math.max(0, share))
  patchPlayback({ volume })
  // 已親手設定，便沒有舊音量要交還了。
  volumeToGiveBack = false
  try {
    localStorage.setItem(VOLUME_KEY, String(volume))
  } catch {
    // 儲存被封鎖時便不保存，行為與未有此機制時相同。
  }
  if (!isInHost()) return
  const now = performance.now()
  if (!done && now - volumeSentAt < 120) return
  volumeSentAt = now
  youtubeMusic({ action: 'volume', percent: Math.round(volume * 100) })
}

// ---------------------------------------------------------------------------
// 隨機、重複、電台、佇列、影片切換
// ---------------------------------------------------------------------------

/** 隨機播放開關（主機端會把整個佇列洗牌並由第一首播起）。 */
export function toggleShuffle(): void {
  const playback = useYouTubeMusic.getState().playback
  if (!playback) return
  if (isInHost()) youtubeMusic({ action: 'shuffle', on: !playback.shuffle })
  patchPlayback({ shuffle: !playback.shuffle })
}

/** 重複模式循環：關閉 → 全部 → 單曲 → 關閉。 */
export function cycleRepeat(): void {
  const playback = useYouTubeMusic.getState().playback
  if (!playback) return
  const order: Record<Repeat, Repeat> = { off: 'all', all: 'one', one: 'off' }
  const repeat = order[playback.repeat]
  if (isInHost()) youtubeMusic({ action: 'repeat', mode: repeat })
  patchPlayback({ repeat })
}

/** 以一首歌開電台（YouTube Music 自己的電台清單）。 */
export function startRadio(item: YouTubeMusicItem): void {
  const video = item.video ?? item.play?.video
  if (!video) return
  playWatch({ video, playlist: `RDAMVM${video}`, params: 'wAEB' }, trackOf(item))
}

/**
 * 把一首歌加入佇列（緊接目前一首之後，或排到最後），並以 toast 告知。
 * 若甚麼都沒在播，便直接播它（與官方選單在空佇列時的行為一致）。
 */
export function queueSong(item: YouTubeMusicItem, next: boolean, words: { next: string; end: string }): void {
  const video = item.video ?? item.play?.video
  if (!video) return
  const playback = useYouTubeMusic.getState().playback
  if (!playback) {
    play(item)
    return
  }
  if (isInHost()) {
    youtubeMusic({ action: 'queue', video, next })
  } else {
    const queue = [...playback.queue]
    queue.splice(next ? playback.index - playback.start + 1 : queue.length, 0, item)
    patchPlayback({ queue })
  }
  showToast(next ? words.next : words.end)
}

/** 歌曲／影片切換。 */
export function setVideo(on: boolean): void {
  if (isInHost()) youtubeMusic({ action: 'video', on })
  patchPlayback({ video: on })
}

// ---------------------------------------------------------------------------
// 喜歡、儲存、toast
// ---------------------------------------------------------------------------

/** 一首歌目前的喜歡狀態：本次改過的優先，否則用主機回報的。 */
export function useRating(track: YouTubeMusicTrack): YouTubeMusicRating {
  return useYouTubeMusic((state) => state.likes[track.video] ?? track.like)
}

/** 喜歡或不喜歡一首歌；再按同一邊便收回。未登入時彈提示並攔下。 */
export function rate(track: YouTubeMusicTrack, rating: 'like' | 'dislike', was: YouTubeMusicRating): void {
  if (!requireSignIn('like') || !track.video) return
  const like: YouTubeMusicRating = was === rating ? 'none' : rating
  if (isInHost()) youtubeMusic({ action: 'like', video: track.video, like })
  useYouTubeMusic.setState({ likes: { ...useYouTubeMusic.getState().likes, [track.video]: like } })
}

/** 專輯或播放清單是否已在音樂庫：本次改過的優先，否則用主機回報的。 */
export function useSaved(playlist: string | undefined, said: boolean | undefined): boolean {
  return useYouTubeMusic((state) => (playlist ? (state.saved[playlist] ?? said ?? false) : false))
}

/** 把專輯或播放清單存入音樂庫（或移除），並以 toast 告知。 */
export function save(playlist: string, on: boolean, words: { saved: string; removed: string }): void {
  if (!requireSignIn('save')) return
  if (isInHost()) youtubeMusic({ action: 'save', playlist, on })
  useYouTubeMusic.setState({ saved: { ...useYouTubeMusic.getState().saved, [playlist]: on } })
  showToast(on ? words.saved : words.removed)
}

let toastSequence = 0
let toastTimer: ReturnType<typeof setTimeout> | undefined

/** 顯示一則短暫提示，約 2.6 秒後自動消失；新提示會取代舊的計時。 */
export function showToast(text: string): void {
  clearTimeout(toastTimer)
  useYouTubeMusic.setState({ toast: { text, id: ++toastSequence } })
  toastTimer = setTimeout(() => useYouTubeMusic.setState({ toast: null }), 2600)
}

// ---------------------------------------------------------------------------
// 等待播放確認與主機播放回報
// ---------------------------------------------------------------------------

/** 要求播放後等主機確認的上限；逾時便視為播不出來。 */
const PLAY_WAIT_MS = 15000
let playWaitTimer: ReturnType<typeof setTimeout> | undefined
/**
 * 已要求播放但主機尚未確認。等待期間主機說「沒在播／還在播舊的」
 * 都只是過渡狀態，不顯示，免得畫面閃爍。
 */
let awaitingPlay = false

function expectPlaying(): void {
  clearTimeout(playWaitTimer)
  awaitingPlay = true
  playWaitTimer = setTimeout(() => {
    awaitingPlay = false
    const playback = useYouTubeMusic.getState().playback
    const now = performance.now()
    useYouTubeMusic.setState({
      playback: playback ? { ...playback, playing: false, loading: false, ...frozenAt(playback, now) } : null,
      unplayed: useYouTubeMusic.getState().unplayed + 1,
    })
  }, PLAY_WAIT_MS)
}

function stopExpecting(): void {
  clearTimeout(playWaitTimer)
  awaitingPlay = false
}

/** 接收主機的播放回報（youtubeMusicPlayback），畫面跟隨它。 */
export function receivePlayback(reported: YouTubeMusicPlayback | null): void {
  if (awaitingPlay && !reported?.playing) return
  if (!reported) {
    stopExpecting()
    useYouTubeMusic.setState({ playback: null, nowPlaying: false })
    return
  }
  const before = useYouTubeMusic.getState().playback
  const now = performance.now()
  const changedSong = before?.track.video !== reported.track.video
  // 封面滑動方向：剛按過上一首、或佇列位置倒退，便向後滑；同一首歌
  // 的回報維持原方向不變。
  const pressedBack = lastSkip?.direction === -1 && now - lastSkip.at < 4000
  const direction: 1 | -1 = !changedSong
    ? (before?.direction ?? 1)
    : pressedBack || reported.index < (before?.index ?? 0)
      ? -1
      : 1
  if (changedSong) lastSkip = null
  if (reported.playing) stopExpecting()
  useYouTubeMusic.setState({
    playback: {
      track: reported.track,
      playing: reported.playing,
      loading: reported.loading,
      position: reported.position,
      at: now,
      duration: reported.duration || reported.track.duration,
      shuffle: reported.shuffle,
      repeat: reported.repeat,
      volume: reported.volume,
      video: reported.video,
      queue: reported.queue,
      start: reported.start,
      index: reported.index,
      from: reported.from,
      ad: reported.ad,
      direction,
    },
  })
  // 播放器一說出自己的音量，便把上次保存的音量交還給它（只做一次，
  // 且相差夠大才需要動手）。
  if (volumeToGiveBack && reported.volume !== null) {
    volumeToGiveBack = false
    const kept = keptVolume()
    if (kept !== null && Math.abs(kept - reported.volume) > 0.005) setVolume(kept, true)
  }
}

// ---------------------------------------------------------------------------
// 預覽環境的自家播放（一般瀏覽器，沒有主機）
// ---------------------------------------------------------------------------

/** 在預覽環境開始播一份清單的某一首。 */
function startPreview(items: YouTubeMusicItem[], index: number, from: string): void {
  const song = items[index]
  if (!song) return
  const before = useYouTubeMusic.getState().playback
  useYouTubeMusic.setState({
    playback: freshPlayback({
      // 預覽的音樂影片有畫面（以封面代替），故 hasVideo 依種類而定。
      track: { ...trackOf(song), hasVideo: song.kind === 'video' },
      duration: secondsOf(song.duration) || 200,
      volume: before?.volume ?? 0.8,
      queue: items,
      index,
      from,
      direction: index < (before?.index ?? 0) ? -1 : 1,
    }),
  })
}

/** 預覽環境的跳歌：規則與主機環境相同（開頭數秒外按上一首是重播本曲）。 */
function previewSkip(direction: 1 | -1): void {
  const playback = useYouTubeMusic.getState().playback
  if (!playback) return
  const now = performance.now()
  if (direction === -1 && positionOf(playback, now) > 3) {
    patchPlayback({ position: 0, at: now })
    return
  }
  const target = playback.index + direction
  if (target < 0) return
  if (target >= playback.queue.length) {
    if (playback.repeat === 'all') startPreview(playback.queue, 0, playback.from)
    else patchPlayback({ playing: false, position: 0, at: now })
    return
  }
  startPreview(playback.queue, target, playback.from)
}

/**
 * 預覽環境專用：應用開啟期間讓歌曲自然播完並接下一首（單曲重複則
 * 回到開頭）。主機環境由網頁播放器自己處理，這裏甚麼都不做。
 */
export function useSongsEnd(): void {
  const playing = useYouTubeMusic((state) => state.playback?.playing ?? false)
  useEffect(() => {
    if (!playing || isInHost()) return
    const timer = setInterval(() => {
      const playback = useYouTubeMusic.getState().playback
      if (!playback || positionOf(playback) < playback.duration) return
      if (playback.repeat === 'one') patchPlayback({ position: 0, at: performance.now() })
      else previewSkip(1)
    }, 400)
    return () => clearInterval(timer)
  }, [playing])
}

// ---------------------------------------------------------------------------
// 與遊戲、儀表板及其他外圍的接線
// ---------------------------------------------------------------------------

/**
 * 把目前播放換成儀表板「正在播放」用的媒體來源格式，連同封面圖；
 * 甚麼都沒播時回傳 null。
 */
export function useYouTubeMusicSource(): { source: MediaSource; artwork: string | null } | null {
  const playback = useYouTubeMusic((state) => state.playback)
  return useMemo(() => {
    if (!playback) return null
    const repeatMode = playback.repeat === 'one' ? 'track' : playback.repeat === 'all' ? 'list' : 'off'
    return {
      source: {
        id: 'yestplay-youtube-music',
        service: 'youTubeMusic',
        title: playback.track.title,
        artist: playback.track.artists,
        album: playback.track.album,
        artwork: null,
        status: playback.playing ? 'playing' : 'paused',
        positionMs: playback.position * 1000,
        positionAt: Math.round(performance.timeOrigin + playback.at),
        durationMs: playback.duration * 1000,
        controls: { playPause: true, next: true, previous: true, shuffle: true, repeat: true },
        shuffle: playback.shuffle,
        repeat: repeatMode,
      },
      artwork: playback.track.image ?? null,
    }
  }, [playback])
}

/** 目前是否正在出聲播放。 */
export function playingNow(): boolean {
  return Boolean(useYouTubeMusic.getState().playback?.playing)
}

/** 暫停正在播的歌（遊戲暫停、切出視窗、車輛斷電時由外圍呼叫）。 */
export function pauseNow(): void {
  const playback = useYouTubeMusic.getState().playback
  if (!playback?.playing) return
  if (isInHost()) {
    youtubeMusic({ action: 'pause' })
    stopExpecting()
  }
  const now = performance.now()
  patchPlayback({ playing: false, ...frozenAt(playback, now) })
}

/** 繼續播放先前暫停的歌（回到遊戲時由外圍呼叫）。 */
export function resumeNow(): void {
  const playback = useYouTubeMusic.getState().playback
  if (!playback || playback.playing) return
  if (isInHost()) youtubeMusic({ action: 'play' })
  patchPlayback({ playing: true, at: performance.now() })
}

/** 目前時刻（performance.now()）；running 時每四分之一秒更新一次，供進度顯示。 */
export function useNow(running: boolean): number {
  const [now, setNow] = useState(() => performance.now())
  useEffect(() => {
    if (!running) return
    const timer = setInterval(() => setNow(performance.now()), 250)
    return () => clearInterval(timer)
  }, [running])
  return now
}

/**
 * 應用開啟期間維持網頁播放器運行：首次掛載時叫主機啟動它（並標記
 * 保存的音量待交還），語言改變時通知主機並清空答案快取——另一種
 * 語言的答案不能再用。
 */
export function useWebPlayer(language: string): void {
  useEffect(() => {
    if (!isInHost()) return
    volumeToGiveBack = true
    youtubeMusic({ action: 'start' })
  }, [])
  useEffect(() => {
    if (!isInHost()) return
    youtubeMusic({ action: 'language', code: language })
    asking.clear()
  }, [language])
}
