import { useEffect, useMemo, useState } from 'react'
import { create } from 'zustand'
import {
  type AppleMusicAnswers,
  type AppleMusicCommand,
  type AppleMusicItem,
  type AppleMusicPlayback,
  type AppleMusicQuestion,
  type AppleMusicRepeat,
  type AppleMusicSection,
  type AppleMusicShelf,
  type AppleMusicTrack,
  isInHost,
  postToHost,
} from '../../../shared/host'
import type { MediaSource } from '../../../shared/media'
import { createAsking } from '../asking'
import { previewAnswer, previewQueue } from './preview'
import { positionOf } from './time'

export { positionOf } from './time'

export type {
  AppleMusicArtist,
  AppleMusicCollection,
  AppleMusicItem,
  AppleMusicLibrary,
  AppleMusicPage,
  AppleMusicResults,
  AppleMusicSection,
  AppleMusicShelf,
  AppleMusicTrack,
} from '../../../shared/host'

/**
 * 音樂 app 的狀態層。
 *
 * 真正播放與回答問題的是主機在隱藏 WebView 裡跑的 Apple Music
 * 網頁播放器（經 MusicKit 取得首頁、新歌、電台、資料庫、搜尋與
 * 專輯內容）。本檔負責三件事：
 *
 * 1. 即時樂觀顯示——用戶按下播放，畫面先當作已播，不等主機確認；
 *    之後主機回報實際播放狀態，畫面再跟隨它修正。
 * 2. 導航狀態——五個分頁各自保留自己的頁面堆疊，互不干擾。
 * 3. 帳戶邊界——登入狀態只知「登入了沒有」，帳戶資料不保存；
 *    答案只供顯示與本次工作階段內返回上一頁之用。登入／登出
 *    一變，舊帳戶留下的一切即時清空、重新查詢。
 *
 * 未登入時與網頁播放器一致：只有新歌、電台與搜尋，每首歌播
 * 90 秒試聽。登入視窗是 MusicKit 自己的，在電腦桌面彈出。
 * 在普通瀏覽器（無主機）開啟時，改由 preview.ts 的虛構音樂庫
 * 回答與播放。
 */

// --- 對外型別 ----------------------------------------------------------------

export type Question = AppleMusicQuestion
export type Answers = AppleMusicAnswers
export type Repeat = AppleMusicRepeat

export type Tab = 'home' | 'new' | 'radio' | 'library' | 'search'
export const TABS: readonly Tab[] = ['home', 'new', 'radio', 'library', 'search']

/**
 * 疊在分頁主頁之上的一頁。帶著被按下的卡片（`item`），令頁面
 * 未載入完成前也能先顯示標題與封面色。
 */
export type View =
  | { id: number; kind: 'collection'; item: AppleMusicItem }
  | { id: number; kind: 'artist'; item: AppleMusicItem }
  | { id: number; kind: 'curator'; item: AppleMusicItem }
  | { id: number; kind: 'results'; query: string }
  | { id: number; kind: 'library'; shelf: AppleMusicShelf; folder?: AppleMusicItem }
  /** 某個區塊的「顯示全部」。 */
  | { id: number; kind: 'section'; section: AppleMusicSection }

/** 正在播放的歌曲來自哪裡（專輯、歌單、電台等）。 */
export interface PlayContext {
  id: string
  name: string
  kind: AppleMusicItem['kind']
}

/**
 * 播放狀態的完整快照。`tracks` 是目前佇列，`index` 指向正在播
 * 的一首；`context` 為 null 代表單曲播放或來源不明。進度以錨點
 * 方式記錄（見 time.ts）：`position` 秒是在 `at` 時刻的進度。
 */
export interface Playback {
  context: PlayContext | null
  tracks: AppleMusicTrack[]
  index: number
  playing: boolean
  /** 已按播放、聲音未到：進度凍結，進度條以呼吸動畫示意等待。 */
  loading: boolean
  position: number
  at: number
  /** 實際可播長度：全曲長度，或未登入時的 90 秒試聽長度。 */
  duration: number
  preview: boolean
  shuffle: boolean
  repeat: Repeat
  /** 播放器音量 0–1；null 代表尚未得知。 */
  volume: number | null
  /** 上次切歌的方向，決定「正在播放」封面往哪邊滑。 */
  direction: 1 | -1
}

/** 資料庫清單的顯示方式：格狀或列表、排序（null 為 Apple Music 預設）、是否只看心水。 */
export interface LibraryLook {
  view: 'grid' | 'list'
  sort: string | null
  filter: 'all' | 'favorites'
}

/** 登入提示出現的原因：加入資料庫，或標記心水。 */
export type Prompt = 'library' | 'favorite'

// --- 常數與模組內部狀態 ------------------------------------------------------

const ACCOUNT_WAIT_MS = 8000
const PREVIEW_SIGN_IN_MS = 1800
const PREVIEW_LENGTH_SECONDS = 90
const PREVIEW_START_VOLUME = 0.8
const PLAY_CONFIRM_WAIT_MS = 10000
const VOLUME_SEND_INTERVAL_MS = 120
const TOAST_VISIBLE_MS = 2600
const RECENT_SEARCH_LIMIT = 10
const SKIP_BACK_RESTART_SECONDS = 3
const BACKWARD_SLIDE_WINDOW_MS = 4000

/** 各資料庫清單的起始顯示方式（跟隨 Apple 的預設：歌單與歌曲用列表，專輯用格狀）。 */
const STARTING_LIBRARY_LOOKS: Record<AppleMusicShelf, LibraryLook> = {
  recent: { view: 'grid', sort: null, filter: 'all' },
  playlists: { view: 'list', sort: null, filter: 'all' },
  albums: { view: 'grid', sort: null, filter: 'all' },
  artists: { view: 'list', sort: null, filter: 'all' },
  songs: { view: 'list', sort: null, filter: 'all' },
}

const EMPTY_VIEWS: Record<Tab, View[]> = { home: [], new: [], radio: [], library: [], search: [] }

let nextViewId = 1
let toastSequence = 0
let toastTimer: ReturnType<typeof setTimeout> | undefined
let playConfirmTimer: ReturnType<typeof setTimeout> | undefined
/** 已要求播放、主機尚未確認：期間主機說「沒在播／還在播舊歌」都只是途中狀態，不上畫面。 */
let awaitingPlayConfirmation = false
let lastVolumeSentAt = 0
/** 最近一次按下的切歌方向，用來決定主機確認切歌時封面往哪邊滑。 */
let lastSkip: { direction: 1 | -1; at: number } | null = null

// --- Store -------------------------------------------------------------------

interface AppleMusicState {
  /** 網頁播放器是否已登入（由主機告知）；null 為尚未得知。 */
  signedIn: boolean | null
  playing: boolean | null
  signingIn: boolean
  /** 帳戶頭像（Apple Music 個人檔案圖片），只供顯示。 */
  avatar: string | null
  tab: Tab
  /** 每個分頁各自的頁面堆疊，陣列尾是正在顯示的一頁。 */
  views: Record<Tab, View[]>
  /** 「正在播放」全屏頁是否開啟。 */
  nowPlaying: boolean
  /** 「正在播放」裡是否以待播清單取代封面。 */
  queue: boolean
  /** 「正在播放」裡是否以歌詞取代封面。 */
  lyrics: boolean
  playback: Playback | null
  /** 本次工作階段內改動過的心水狀態，按歌曲編號記錄；其餘以主機答案為準。 */
  favorites: Record<string, boolean>
  /** 本次工作階段內加入資料庫的項目，按編號記錄。 */
  added: Record<string, boolean>
  /** 正在顯示的提示訊息（例如「已加入資料庫」）。 */
  toast: { text: string; id: number } | null
  /** 最近搜尋選過的項目，新至舊。 */
  recent: AppleMusicItem[]
  /** 疊在 app 之上的登入提示。 */
  prompt: Prompt | null
  /** 要求播放卻未獲主機確認的次數，畫面據此提示播放失敗。 */
  unplayed: number
  /** 各資料庫清單目前的顯示方式（本次工作階段內的選擇）。 */
  libraryLooks: Record<AppleMusicShelf, LibraryLook>
}

export const useAppleMusic = create<AppleMusicState>()(() => ({
  // 無主機的瀏覽器預覽沒有人會告知登入狀態，直接由未登入開始。
  signedIn: isInHost() ? null : false,
  playing: null,
  signingIn: false,
  avatar: null,
  tab: 'home',
  views: EMPTY_VIEWS,
  nowPlaying: false,
  queue: false,
  lyrics: false,
  playback: null,
  favorites: {},
  added: {},
  toast: null,
  recent: [],
  prompt: null,
  unplayed: 0,
  libraryLooks: STARTING_LIBRARY_LOOKS,
}))

/** 向主機送出一個 Apple Music 指令。 */
export function appleMusic(command: AppleMusicCommand): void {
  postToHost({ type: 'appleMusic', command })
}

/** 合併更新播放狀態；沒有播放狀態時甚麼都不做。 */
function patchPlayback(change: Partial<Playback>): void {
  const playback = useAppleMusic.getState().playback
  if (playback) useAppleMusic.setState({ playback: { ...playback, ...change } })
}

/** 一首歌實際可播的長度：已登入播全曲，未登入只播試聽段。 */
function playableLength(track: AppleMusicTrack): number {
  return useAppleMusic.getState().signedIn ? track.duration : Math.min(PREVIEW_LENGTH_SECONDS, track.duration)
}

export function currentTrack(playback: Playback | null): AppleMusicTrack | null {
  return playback ? (playback.tracks[playback.index] ?? null) : null
}

/** 改動某個資料庫清單的顯示方式，其餘清單不受影響。 */
export function setLibraryLook(shelf: AppleMusicShelf, change: Partial<LibraryLook>): void {
  const looks = useAppleMusic.getState().libraryLooks
  useAppleMusic.setState({ libraryLooks: { ...looks, [shelf]: { ...looks[shelf], ...change } } })
}

// --- 向主機查詢 --------------------------------------------------------------

/**
 * 查詢接線：有主機時把問題連同編號送去主機、等它以同一編號
 * 回答；無主機時由預覽音樂庫作答。答案在本次工作階段內快取，
 * 返回上一頁不必重問。
 */
const asking = createAsking<Question, Answers>(
  (id, question) => appleMusic({ action: 'ask', id, question }),
  previewAnswer,
  isInHost,
)

/** 取得一個問題的答案：快取有就用快取，`fresh` 或未問過才向主機查詢。 */
export const ask = asking.ask
/**
 * 訂閱一個問題的答案：未到時為 null，並附是否查詢失敗與重新
 * 查詢的方法；問題改變時自動重問。內容會隨使用而變的頁面
 * （首頁的最近播放、資料庫）可傳 `refresh`：它一改變（頁面
 * 再次顯示）便重新查詢，查詢期間先顯示舊答案；頁面全新開啟
 * 而答案已有快取時亦會背景重問。
 */
export const useAsked = asking.useAsked
/** 主機回傳的答案（appleMusicAnswer）由此進入，按編號配對問題。 */
export const receiveAnswer = asking.receive

/**
 * 數一頁被「再次顯示」的次數：被其他頁蓋住、或分頁被切走後
 * 再回來，都算一次。頁面用它觸發重新查詢。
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

// --- 帳戶 --------------------------------------------------------------------

/**
 * 登入狀態的三態讀法。網頁播放器啟動需時，狀態未明時先顯示
 * 「未知」；等足 `ACCOUNT_WAIT_MS` 仍無消息，便當作未登入，
 * 不讓畫面無限期等待。
 */
export function useAccount(): 'in' | 'out' | 'unknown' {
  const signedIn = useAppleMusic((state) => state.signedIn)
  const [waitedLongEnough, setWaitedLongEnough] = useState(false)
  useEffect(() => {
    if (signedIn !== null) return
    const timer = setTimeout(() => setWaitedLongEnough(true), ACCOUNT_WAIT_MS)
    return () => clearTimeout(timer)
  }, [signedIn])
  if (signedIn === null) return waitedLongEnough ? 'out' : 'unknown'
  return signedIn ? 'in' : 'out'
}

/** 登入：主機在電腦桌面彈出 MusicKit 視窗；預覽則稍等片刻當作完成。 */
export function signIn(): void {
  useAppleMusic.setState({ prompt: null })
  if (isInHost()) {
    appleMusic({ action: 'signIn' })
    return
  }
  useAppleMusic.setState({ signingIn: true })
  setTimeout(() => useAppleMusic.setState({ signingIn: false, signedIn: true }), PREVIEW_SIGN_IN_MS)
}

export function signOut(): void {
  if (isInHost()) appleMusic({ action: 'signOut' })
  else useAppleMusic.setState({ signedIn: false })
}

/** 已登入才放行；未登入則彈出登入提示並攔下。回傳是否可繼續。 */
function requireSignedIn(prompt: Prompt): boolean {
  if (useAppleMusic.getState().signedIn) return true
  useAppleMusic.setState({ prompt })
  return false
}

// 登入狀態一變（首次得知不算），上一個帳戶留下的一切即時清空：
// 答案快取、播放、心水、已加入、搜尋紀錄與頁面堆疊全部重置，
// 內容按新狀態重新查詢。登出後若停在需要登入的分頁，改去新歌頁。
useAppleMusic.subscribe((state, before) => {
  if (state.signedIn === before.signedIn || before.signedIn === null) return
  asking.clear()
  const strandedOnSignedInTab = !state.signedIn && (state.tab === 'library' || state.tab === 'home')
  useAppleMusic.setState({
    playback: null,
    nowPlaying: false,
    favorites: {},
    added: {},
    recent: [],
    views: EMPTY_VIEWS,
    tab: strandedOnSignedInTab ? 'new' : state.tab,
  })
})

// --- 導航 --------------------------------------------------------------------

/** 切換分頁；按正在顯示的分頁則回到該分頁的主頁（Apple 的慣例）。 */
export function openTab(tab: Tab): void {
  const { tab: current, views } = useAppleMusic.getState()
  if (current === tab) useAppleMusic.setState({ views: { ...views, [tab]: [] } })
  else useAppleMusic.setState({ tab })
}

type WithoutId<T> = T extends unknown ? Omit<T, 'id'> : never

/** 在目前分頁的堆疊上再疊一頁。 */
export function openView(view: WithoutId<View>): void {
  const { tab, views } = useAppleMusic.getState()
  useAppleMusic.setState({ views: { ...views, [tab]: [...views[tab], { ...view, id: nextViewId++ } as View] } })
}

/** 按下一張卡：電台與歌曲即時播放，資料夾開資料庫頁，其餘開對應頁面。 */
export function openItem(item: AppleMusicItem): void {
  switch (item.kind) {
    case 'station':
    case 'song':
      play(item)
      break
    case 'folder':
      openView({ kind: 'library', shelf: 'playlists', folder: item })
      break
    case 'artist':
      openView({ kind: 'artist', item })
      break
    case 'curator':
      openView({ kind: 'curator', item })
      break
    default:
      openView({ kind: 'collection', item })
  }
}

/** 開啟歌曲所屬專輯的頁面（由「正在播放」的專輯名或歌曲列進入）。 */
export function openAlbum(track: AppleMusicTrack): void {
  if (!track.albumId) return
  openView({
    kind: 'collection',
    item: {
      id: track.albumId,
      kind: 'album',
      name: track.album,
      by: track.artist,
      note: '',
      image: track.image,
      wide: null,
      color: track.color,
      explicit: false,
      live: false,
    },
  })
}

/** 開啟歌手頁面；只有編號與名字時先砌一張佔位卡，內容載入後補齊。 */
export function openArtist(id: string, name: string): void {
  openView({
    kind: 'artist',
    item: {
      id,
      kind: 'artist',
      name,
      by: '',
      note: '',
      image: null,
      wide: null,
      color: '#2c2c2e',
      explicit: false,
      live: false,
    },
  })
}

/** 返回上一頁：移走目前分頁堆疊的頂頁。 */
export function goBack(): void {
  const { tab, views } = useAppleMusic.getState()
  useAppleMusic.setState({ views: { ...views, [tab]: views[tab].slice(0, -1) } })
}

/** 記住搜尋選過的項目（去重、新至舊、只留最近數項），供「最近搜尋」顯示。 */
export function remember(item: AppleMusicItem): void {
  const others = useAppleMusic.getState().recent.filter((entry) => entry.id !== item.id)
  useAppleMusic.setState({ recent: [item, ...others].slice(0, RECENT_SEARCH_LIMIT) })
}

export function clearRecent(): void {
  useAppleMusic.setState({ recent: [] })
}

// --- 播放確認的等候 ----------------------------------------------------------

/**
 * 剛要求播放：給主機 `PLAY_CONFIRM_WAIT_MS` 確認真的播起來。
 * 逾時仍未確認，畫面停止假裝在播、凍結進度，並累計一次失敗，
 * 讓介面提示用戶播不了。
 */
function expectPlaying(): void {
  clearTimeout(playConfirmTimer)
  awaitingPlayConfirmation = true
  playConfirmTimer = setTimeout(() => {
    awaitingPlayConfirmation = false
    const playback = useAppleMusic.getState().playback
    const now = performance.now()
    useAppleMusic.setState({
      playback: playback ? { ...playback, playing: false, position: positionOf(playback, now), at: now } : null,
      unplayed: useAppleMusic.getState().unplayed + 1,
    })
  }, PLAY_CONFIRM_WAIT_MS)
}

/** 不再等候播放確認（已確認、已暫停、或已無歌可播）。 */
function stopExpecting(): void {
  clearTimeout(playConfirmTimer)
  awaitingPlayConfirmation = false
}

// --- 開始播放 ----------------------------------------------------------------

/**
 * 播一組歌曲：專輯、歌單，或一張清單（`context` 為 null）。
 * `index` 為起始曲序；為 null 時由頭播，隨機模式則隨機挑一首。
 * 畫面即時顯示新佇列，主機隨後回報的實際狀態會再修正它。
 */
export function playFrom(
  context: AppleMusicItem | null,
  tracks: AppleMusicTrack[],
  index: number | null,
  shuffle?: boolean,
): void {
  if (tracks.length === 0) return
  const previous = useAppleMusic.getState().playback
  const shuffled = shuffle ?? previous?.shuffle ?? false
  const startIndex = index ?? (shuffled ? Math.floor(Math.random() * tracks.length) : 0)

  if (isInHost()) {
    // 資料庫清單與搜尋結果按歌曲清單播放；專輯與歌單按其本身播放。
    // 起始曲在這裡選定（隨機模式亦然），主機由該曲開始。
    const asSongList = !context || context.kind === 'artist'
    appleMusic({
      action: 'play',
      ...(asSongList ? { songs: tracks.map((track) => track.id) } : { id: context.id }),
      index: startIndex,
      shuffle: shuffled,
    })
    expectPlaying()
  }

  useAppleMusic.setState({
    playback: {
      context: context ? { id: context.id, name: context.name, kind: context.kind } : null,
      tracks,
      index: startIndex,
      playing: true,
      loading: isInHost(),
      position: 0,
      at: performance.now(),
      duration: playableLength(tracks[startIndex]),
      preview: !useAppleMusic.getState().signedIn,
      shuffle: shuffled,
      repeat: previous?.repeat ?? 'off',
      volume: previous?.volume ?? (isInHost() ? null : PREVIEW_START_VOLUME),
      direction: 1,
    },
  })
}

/**
 * 按一張電台卡或歌曲卡即時播放。歌曲由其所屬專輯、由該曲開始
 * 播。主機模式下先砌一首佔位歌曲顯示，主機回報後換成真資料；
 * 預覽模式則由虛構音樂庫組出佇列。
 */
export function play(item: AppleMusicItem): void {
  if (!isInHost()) {
    const queue = previewQueue(item)
    if (queue) playFrom(queue.context, queue.tracks, Math.max(0, queue.index))
    return
  }
  appleMusic({ action: 'play', id: item.id })
  expectPlaying()
  const previous = useAppleMusic.getState().playback
  const placeholder: AppleMusicTrack = {
    id: item.id,
    name: item.name,
    artist: item.by,
    album: '',
    albumId: null,
    artistId: null,
    image: item.image,
    color: item.color,
    duration: 0,
    explicit: item.explicit,
    number: null,
  }
  useAppleMusic.setState({
    playback: {
      context: item.kind === 'station' ? { id: item.id, name: item.name, kind: 'station' } : null,
      tracks: [placeholder],
      index: 0,
      playing: true,
      loading: true,
      position: 0,
      at: performance.now(),
      duration: 0,
      preview: false,
      shuffle: previous?.shuffle ?? false,
      repeat: previous?.repeat ?? 'off',
      volume: previous?.volume ?? null,
      direction: 1,
    },
  })
}

// --- 播放控制 ----------------------------------------------------------------

export function playOrPause(): void {
  const playback = useAppleMusic.getState().playback
  if (!playback) return
  const now = performance.now()
  if (isInHost()) {
    appleMusic({ action: playback.playing ? 'pause' : 'play' })
    if (playback.playing) stopExpecting()
    else expectPlaying()
  }
  patchPlayback({
    playing: !playback.playing,
    loading: isInHost() && !playback.playing,
    position: positionOf(playback, now),
    at: now,
  })
}

/**
 * 下一首或上一首。上一首在歌曲開頭數秒內才是真的上一首，之後
 * 按下是回到本曲開頭。主機模式只下令並凍結進度等確認；預覽
 * 模式由本機決定：隨機模式的下一首隨機挑另一首，播過最後一首
 * 只有在重複模式下才繞回開頭，否則停在第一首的開頭。
 */
export function skip(direction: 1 | -1): void {
  const playback = useAppleMusic.getState().playback
  if (!playback) return
  const now = performance.now()

  if (isInHost()) {
    lastSkip = { direction, at: now }
    appleMusic({ action: direction === 1 ? 'next' : 'previous' })
    // 等新歌期間進度凍結、進度條呼吸示意。
    if (playback.playing) patchPlayback({ loading: true, position: positionOf(playback, now), at: now })
    return
  }

  if (direction === -1 && positionOf(playback, now) > SKIP_BACK_RESTART_SECONDS) {
    patchPlayback({ position: 0, at: now })
    return
  }
  const count = playback.tracks.length
  let target = playback.index + direction
  if (playback.shuffle && direction === 1 && count > 1) {
    target = (playback.index + 1 + Math.floor(Math.random() * (count - 1))) % count
  }
  if (target >= count) {
    if (playback.repeat === 'off') {
      patchPlayback({ index: 0, playing: false, position: 0, at: now })
      return
    }
    target = 0
  }
  const nextIndex = Math.max(0, target)
  patchPlayback({
    index: nextIndex,
    position: 0,
    at: now,
    direction,
    duration: playableLength(playback.tracks[nextIndex]),
  })
}

/** 按待播清單裡的一首（目前歌曲之後 `offset` 首），即時跳播。 */
export function jumpTo(offset: number): void {
  const playback = useAppleMusic.getState().playback
  const song = playback?.tracks[playback.index + offset]
  if (!playback || !song) return
  if (isInHost()) appleMusic({ action: 'jump', offset })
  patchPlayback({
    loading: isInHost(),
    index: playback.index + offset,
    position: 0,
    at: performance.now(),
    direction: 1,
    duration: playableLength(song),
  })
}

/**
 * 設定音量（0–1）。畫面即時反映；送往主機的指令節流至每
 * `VOLUME_SEND_INTERVAL_MS` 最多一次，但拖放結束（`done`）的
 * 最後一個值必定送出，不會遺失。
 */
export function setVolume(share: number, done = false): void {
  const volume = Math.min(1, Math.max(0, share))
  patchPlayback({ volume })
  if (!isInHost()) return
  const now = performance.now()
  if (!done && now - lastVolumeSentAt < VOLUME_SEND_INTERVAL_MS) return
  lastVolumeSentAt = now
  appleMusic({ action: 'volume', percent: Math.round(volume * 100) })
}

export function seek(seconds: number): void {
  const target = Math.max(0, seconds)
  if (isInHost()) appleMusic({ action: 'seek', seconds: target })
  patchPlayback({ position: target, at: performance.now() })
}

export function toggleShuffle(): void {
  const playback = useAppleMusic.getState().playback
  if (!playback) return
  if (isInHost()) appleMusic({ action: 'shuffle', on: !playback.shuffle })
  patchPlayback({ shuffle: !playback.shuffle })
}

/** 重複模式依 Apple 的次序循環：關閉 → 全部 → 單曲 → 關閉。 */
export function cycleRepeat(): void {
  const playback = useAppleMusic.getState().playback
  if (!playback) return
  const nextRepeat: Record<Repeat, Repeat> = { off: 'all', all: 'one', one: 'off' }
  const repeat = nextRepeat[playback.repeat]
  if (isInHost()) appleMusic({ action: 'repeat', mode: repeat })
  patchPlayback({ repeat })
}

/** 預覽模式一首歌播完：單曲重複就重播本曲，否則去下一首。 */
function handleSongEnded(): void {
  const playback = useAppleMusic.getState().playback
  if (!playback) return
  if (playback.repeat === 'one') patchPlayback({ position: 0, at: performance.now() })
  else skip(1)
}

// --- 主機回報的實際播放狀態 --------------------------------------------------

/**
 * 主機回報正在播甚麼（appleMusicPlayback），畫面跟隨它。
 *
 * 若剛要求播放而主機尚未確認，期間回報「沒在播」只是途中狀態，
 * 直接忽略，免得畫面閃回舊樣子。確認在播後停止等候；回報無歌
 * 則清空播放並關閉「正在播放」頁。
 *
 * 封面滑動方向：剛按過「上一首」不久就往回滑，其餘往前滑；
 * 同一首歌的狀態更新沿用原方向。
 */
export function receivePlayback(incoming: AppleMusicPlayback | null): void {
  if (awaitingPlayConfirmation && !incoming?.playing) return
  if (!incoming?.track) {
    stopExpecting()
    useAppleMusic.setState({ playback: null, nowPlaying: false })
    return
  }
  const previous = useAppleMusic.getState().playback
  const previousTrack = currentTrack(previous)
  const now = performance.now()
  const sameTrack = previousTrack?.id === incoming.track.id
  const pressedBackRecently = lastSkip?.direction === -1 && now - lastSkip.at < BACKWARD_SLIDE_WINDOW_MS
  const direction: 1 | -1 = sameTrack ? (previous?.direction ?? 1) : pressedBackRecently ? -1 : 1
  if (!sameTrack) lastSkip = null
  if (incoming.playing) stopExpecting()

  // 主機說的心水狀態是最新的；沒說就保留本機已知的。
  const { favorites } = useAppleMusic.getState()
  const reportedFavorite = incoming.track.favorite
  useAppleMusic.setState({
    playback: {
      context: incoming.context,
      tracks: [incoming.track, ...incoming.next],
      index: 0,
      playing: incoming.playing,
      loading: incoming.loading ?? false,
      position: incoming.position,
      at: now,
      duration: incoming.duration || incoming.track.duration,
      preview: incoming.preview,
      shuffle: incoming.shuffle,
      repeat: incoming.repeat,
      volume: incoming.volume,
      direction,
    },
    favorites: reportedFavorite == null ? favorites : { ...favorites, [incoming.track.id]: reportedFavorite },
  })
}

// --- 心水、資料庫與提示訊息 --------------------------------------------------

/** 顯示一則短暫提示訊息，逾時自動消失；新訊息取代舊訊息並重新計時。 */
export function showToast(text: string): void {
  clearTimeout(toastTimer)
  useAppleMusic.setState({ toast: { text, id: ++toastSequence } })
  toastTimer = setTimeout(() => useAppleMusic.setState({ toast: null }), TOAST_VISIBLE_MS)
}

/** 一首歌是否心水：本機改動過的以本機為準，否則以主機答案為準。 */
export function useFavorite(track: AppleMusicTrack): boolean {
  return useAppleMusic((state) => state.favorites[track.id] ?? track.favorite ?? false)
}

/** 標記或取消心水，並以提示訊息告知；未登入則先彈登入提示。 */
export function toggleFavorite(track: AppleMusicTrack, favorite: boolean, words: { on: string; off: string }): void {
  if (!requireSignedIn('favorite')) return
  if (isInHost()) appleMusic({ action: 'favorite', id: track.id, on: !favorite })
  useAppleMusic.setState({ favorites: { ...useAppleMusic.getState().favorites, [track.id]: !favorite } })
  showToast(favorite ? words.off : words.on)
}

/** 專輯、歌單或歌曲是否已在資料庫：資料庫本身的項目恆為是，其餘看本次加入紀錄。 */
export function useAdded(id: string): boolean {
  return useAppleMusic((state) => id.startsWith('library-') || (state.added[id] ?? false))
}

/** 加入資料庫，並以提示訊息告知；未登入則先彈登入提示。 */
export function addToLibrary(id: string, words: { added: string }): void {
  if (!requireSignedIn('library')) return
  if (isInHost()) appleMusic({ action: 'add', id })
  useAppleMusic.setState({ added: { ...useAppleMusic.getState().added, [id]: true } })
  showToast(words.added)
}

// --- 供駕駛室其他部分使用 ----------------------------------------------------

/**
 * 把目前播放包裝成儀表板「正在播放」認識的媒體來源，連同封面；
 * 無歌播放時為 null。進度以錨點原值換算（毫秒與絕對時刻），
 * 由接收方自行推算。
 */
export function useAppleMusicSource(): { source: MediaSource; artwork: string | null } | null {
  const playback = useAppleMusic((state) => state.playback)
  return useMemo(() => {
    const track = currentTrack(playback)
    if (!playback || !track) return null
    const repeatMode: Record<Repeat, 'track' | 'list' | 'off'> = { one: 'track', all: 'list', off: 'off' }
    return {
      source: {
        id: 'westplay-apple-music',
        service: 'appleMusic',
        title: track.name,
        artist: track.artist,
        album: track.album,
        artwork: null,
        status: playback.playing ? 'playing' : 'paused',
        positionMs: playback.position * 1000,
        positionAt: Math.round(performance.timeOrigin + playback.at),
        durationMs: playback.duration * 1000,
        controls: { playPause: true, next: true, previous: true, shuffle: true, repeat: true },
        shuffle: playback.shuffle,
        repeat: repeatMode[playback.repeat],
      },
      artwork: track.image,
    }
  }, [playback])
}

/** 此刻是否正在播放（供跟隨遊戲的暫停邏輯查詢）。 */
export function playingNow(): boolean {
  return Boolean(useAppleMusic.getState().playback?.playing)
}

/** 暫停播放（遊戲暫停、切出遊戲、車輛斷電時由共用邏輯呼叫）。 */
export function pauseNow(): void {
  const playback = useAppleMusic.getState().playback
  if (!playback?.playing) return
  const now = performance.now()
  if (isInHost()) {
    appleMusic({ action: 'pause' })
    stopExpecting()
  }
  patchPlayback({ playing: false, position: positionOf(playback, now), at: now })
}

/** 恢復先前暫停的播放（回到遊戲時由共用邏輯呼叫）。 */
export function resumeNow(): void {
  const playback = useAppleMusic.getState().playback
  if (!playback || playback.playing) return
  if (isInHost()) {
    appleMusic({ action: 'play' })
    expectPlaying()
  }
  patchPlayback({ playing: true, loading: isInHost(), at: performance.now() })
}

// --- 畫面時鐘與生命週期 ------------------------------------------------------

/** 一個每四分之一秒跳動的時鐘讀數（`performance.now()`），供進度顯示推算；不運行時凍結。 */
export function useNow(running: boolean): number {
  const [now, setNow] = useState(() => performance.now())
  useEffect(() => {
    if (!running) return
    const timer = setInterval(() => setNow(performance.now()), 250)
    return () => clearInterval(timer)
  }, [running])
  return now
}

/** app 開啟期間：叫主機啟動隱藏的網頁播放器，它會回報登入狀態。 */
export function useWebPlayer(): void {
  useEffect(() => {
    if (isInHost()) appleMusic({ action: 'start' })
  }, [])
}

/** 預覽模式下歌曲播完自動接下一首（主機模式由主機自己接）。 */
export function useSongsEnd(): void {
  const playing = useAppleMusic((state) => state.playback?.playing ?? false)
  useEffect(() => {
    if (!playing || isInHost()) return
    const timer = setInterval(() => {
      const playback = useAppleMusic.getState().playback
      if (playback && positionOf(playback) >= playback.duration) handleSongEnded()
    }, 400)
    return () => clearInterval(timer)
  }, [playing])
}
