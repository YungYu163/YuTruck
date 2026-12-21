import { useEffect, useMemo, useState } from 'react'
import { create } from 'zustand'
import { createAsking } from '../asking'
import {
  isInHost,
  postToHost,
  type SpotifyAnswers,
  type SpotifyCommand,
  type SpotifyItem,
  type SpotifyPlayback,
  type SpotifyQuestion,
  type SpotifyRepeat,
  type SpotifyTrack,
} from '../../../shared/host'
import type { MediaSource } from '../../../shared/media'
import { forgetKept, keep } from './kept'
import { previewAnswer } from './preview'

export type {
  SpotifyArtist,
  SpotifyArtistName,
  SpotifyCategory,
  SpotifyCollection,
  SpotifyHome,
  SpotifyItem,
  SpotifyResults,
  SpotifyTrack,
} from '../../../shared/host'

/**
 * Spotify app 的狀態層。介面是自家繪製、仿 Spotify 外觀；真正播放與答問
 * （首頁、音樂庫、搜尋、播放清單歌曲）的是宿主在隱藏 WebView 內跑的
 * Spotify 網頁播放器，做法與 YouTube app 相同。操作先即時反映在畫面
 * （按下歌曲即顯示在本機播放），其後跟隨 Spotify 回報的實際狀態，
 * 不論在本機還是帳戶的其他裝置（Spotify Connect）。
 * 在一般瀏覽器開啟時，改由虛構的預覽資料作答與模擬播放（preview.ts）。
 *
 * 未登入時如同 Spotify 網頁版的預覽：可看公開首頁與頁面，
 * 但播放或收藏會先要求登入。登入／註冊用 Spotify 自家頁面，
 * 在電腦桌面另開視窗進行。宿主只回報登入與否，不透露其他帳戶資料；
 * 答案只作顯示與本節階段內返回之用，另有少量快取見 kept.ts。
 */

export type Question = SpotifyQuestion
export type Answers = SpotifyAnswers
export type Repeat = SpotifyRepeat

export type Tab = 'home' | 'search' | 'library'

/** 疊在分頁自身頁面之上的子頁。 */
export type View =
  | { id: number; kind: 'collection'; uri: string }
  | { id: number; kind: 'artist'; uri: string }
  | { id: number; kind: 'results'; query: string }
  /** 某個架的「顯示全部」：該架的全部卡片。 */
  | { id: number; kind: 'shelf'; title: string; items: SpotifyItem[] }

/** 現正播放的音樂來自哪裡。 */
export interface PlayContext {
  uri: string
  name: string
  kind: 'playlist' | 'album' | 'artist' | 'show' | 'liked'
}

/**
 * 播放狀態：現播歌曲（tracks 的 index 處）、其後排隊的歌曲、
 * 來源（null 表示來源不明、在別處開始播放），以及播放進度。
 */
export interface Playback {
  context: PlayContext | null
  tracks: SpotifyTrack[]
  index: number
  playing: boolean
  /** 在 at 時刻（performance.now()）已播的秒數；播放中由此繼續推進。 */
  position: number
  at: number
  shuffle: boolean
  repeat: Repeat
  /** 播放裝置的音量，0 至 1；null 表示裝置不接受設定。 */
  volume: number | null
  /** 在本程式內播放，而非帳戶的其他裝置（Spotify Connect）。 */
  here: boolean
  /** 上次換歌的方向，供「正在播放」封面滑動動畫用。 */
  direction: 1 | -1
}

/** 登入提示出現的原因：要播放（附其封面）、要收藏、要建立播放清單。 */
export interface Prompt {
  reason: 'play' | 'save' | 'playlist'
  cover: Pick<SpotifyItem, 'name' | 'kind' | 'image' | 'color'> | null
}

interface SpotifyState {
  /** 網頁播放器是否已登入（宿主回報）；null 表示尚未得知。 */
  signedIn: boolean | null
  /**
   * 頁內播放器是否正在播放，以頁面即時回報為準（null 表示尚未得知）。
   * 本機播放狀態按此顯示，不等 Spotify 伺服器稍後才到的說法——
   * 暫停之前發出的伺服器訊息可能在暫停之後才送達、仍稱播放中。
   */
  playing: boolean | null
  signingIn: boolean
  tab: Tab
  /** 每個分頁各自的子頁疊，正在顯示的是最後一頁（各分頁保留離開時的樣子）。 */
  views: Record<Tab, View[]>
  /** 「正在播放」頁是否開啟（蓋在 app 之上）。 */
  nowPlaying: boolean
  /** 「正在播放」是否在封面旁顯示播放佇列。 */
  queue: boolean
  /** 「正在播放」是否以歌詞取代封面。 */
  lyrics: boolean
  playback: Playback | null
  /** 本節階段內改動過的收藏狀態（按讚歌曲與音樂庫），以 uri 為鍵；其餘以 Spotify 的 saved 為準。 */
  saved: Record<string, boolean>
  /** 正在顯示的提示訊息，例如「已加入按讚歌曲」。 */
  toast: { text: string; id: number } | null
  /** 搜尋時選過的項目，新至舊：「最近搜尋」。 */
  recent: SpotifyItem[]
  /**
   * 播放來源改變後稍等片刻便加一，觸發首頁「最近播放」重新查詢
   * （屆時 Spotify 已把這次播放計算在內）。
   */
  played: number
  /** 未登入時蓋在 app 上的登入邀請。 */
  prompt: Prompt | null
  /** 未獲 Spotify 確認的播放要求次數；每次都會向玩家表示播放不到。 */
  unplayed: number
}

// ---- 時間與數值常數 -------------------------------------------------------

/** 等網頁播放器回報登入狀態的上限；逾時當作未登入顯示。 */
const ACCOUNT_WAIT_MS = 8000
/** 預覽模式下，模擬在電腦上完成登入所需的時間。 */
const PREVIEW_SIGN_IN_MS = 1800
/** 要求播放後，Spotify 須在此時限內回報正在播放，否則當作播放失敗。 */
const PLAY_CONFIRM_MS = 8000
/** 新來源開始播放後隔多久才重新查詢首頁「最近播放」。 */
const RECENT_REFRESH_MS = 6000
/** 提示訊息停留時間。 */
const TOAST_MS = 2600
/** 音量拖動時送往 Spotify 的最短間隔（放手時必定再送最後一次）。 */
const VOLUME_SEND_GAP_MS = 150
/** 換歌方向滑動動畫認可「按了上一首」的時窗。 */
const SKIP_DIRECTION_MS = 4000
/** 預覽模式的起始音量。 */
const PREVIEW_VOLUME = 0.8
/** 音量持久化鍵名沿用舊值，令已存的音量繼續有效。 */
const VOLUME_KEY = 'westplay.spotify.volume'

// ---- 模組內部可變狀態 -----------------------------------------------------

let nextViewId = 1
let playConfirmTimer: ReturnType<typeof setTimeout> | undefined
let recentRefreshTimer: ReturnType<typeof setTimeout> | undefined
let lastPlayedSource: string | null = null
let lastVolumeSentAt = 0
/** 上次在本機設定的音量是否仍待交還給剛啟動的播放器。 */
let volumeAwaitingRestore = false
/** 上次按的跳歌方向與時刻，供封面滑動方向判斷。 */
let lastSkip: { direction: 1 | -1; at: number } | null = null
let toastCounter = 0
let toastTimer: ReturnType<typeof setTimeout> | undefined

// ---- 商店與宿主通道 -------------------------------------------------------

export const useSpotify = create<SpotifyState>()(() => ({
  // 不在宿主內（一般瀏覽器）無人回報登入狀態：預覽由未登入開始。
  signedIn: isInHost() ? null : false,
  playing: null,
  signingIn: false,
  tab: 'home',
  views: { home: [], search: [], library: [] },
  nowPlaying: false,
  queue: false,
  lyrics: false,
  playback: null,
  saved: {},
  toast: null,
  recent: [],
  played: 0,
  prompt: null,
  unplayed: 0,
}))

/** 向宿主送出 Spotify 指令。 */
export function spotify(command: SpotifyCommand): void {
  postToHost({ type: 'spotify', command })
}

function patch(patchState: Partial<SpotifyState>): void {
  useSpotify.setState(patchState)
}

/** 即時反映播放狀態的改動（其後以 Spotify 回報為準）；沒有播放狀態時不做事。 */
function patchPlayback(change: Partial<Playback>): void {
  const { playback } = useSpotify.getState()
  if (playback) patch({ playback: { ...playback, ...change } })
}

// ---- 帳戶 -----------------------------------------------------------------

/**
 * 登入狀態：已登入、未登入或尚未得知（網頁播放器啟動中）。
 * 最遲 ACCOUNT_WAIT_MS 便有定論——逾時當作未登入，
 * 反正載入不到的播放器也播不了歌。
 */
export function useAccount(): 'in' | 'out' | 'unknown' {
  const signedIn = useSpotify((state) => state.signedIn)
  const [waited, setWaited] = useState(false)
  useEffect(() => {
    if (signedIn !== null) return
    const timer = setTimeout(() => setWaited(true), ACCOUNT_WAIT_MS)
    return () => clearTimeout(timer)
  }, [signedIn])
  if (signedIn === null) return waited ? 'out' : 'unknown'
  return signedIn ? 'in' : 'out'
}

function beginSignIn(action: 'signIn' | 'signUp'): void {
  patch({ prompt: null })
  if (isInHost()) {
    spotify({ action })
    return
  }
  // 預覽：假裝在電腦上登入，稍後完成。
  patch({ signingIn: true })
  setTimeout(() => patch({ signingIn: false, signedIn: true }), PREVIEW_SIGN_IN_MS)
}

/** 在電腦桌面視窗開啟 Spotify 登入。 */
export function logIn(): void {
  beginSignIn('signIn')
}

/** 在同一視窗開啟 Spotify 註冊；帳戶建好後即為登入狀態。 */
export function signUp(): void {
  beginSignIn('signUp')
}

export function logOut(): void {
  if (isInHost()) spotify({ action: 'signOut' })
  else patch({ signedIn: false })
}

/** 已登入才繼續；未登入則顯示登入提示（附原因與待播封面）並回傳 false。 */
function requireSignedIn(prompt: Prompt): boolean {
  if (useSpotify.getState().signedIn) return true
  patch({ prompt })
  return false
}

// ---- 向 Spotify 提問 ------------------------------------------------------

/**
 * 把值得快取的答案存起（見 kept.ts）：已登入首頁的「最近播放」一帶
 * （不含分面）與音樂庫清單，下次開 app 即時顯示。
 */
function cacheAnswer(question: Question, answer: unknown): void {
  if (question.ask === 'home' && question.signedIn && !question.facet) {
    const home = answer as Answers['home']
    const shelf = home.sections.find((section) => section.recent)
    keep({
      shortcuts: home.shortcuts,
      recent: shelf ? { title: shelf.title, items: shelf.items } : null,
    })
  } else if (question.ask === 'library') {
    keep({ library: answer as Answers['library'] })
  }
}

const asking = createAsking<Question, Answers>(
  (id, question) => spotify({ action: 'ask', id, question }),
  previewAnswer,
  isInHost,
  cacheAnswer,
)

/** 取得某問題的答案：本節階段已知便直接用，否則（或要求 fresh）向 Spotify 查詢。 */
export const ask = asking.ask
/**
 * 訂閱某問題的答案：答案未到時為 null，另附是否查詢失敗與重新查詢的方法；
 * 問題改變時自動重新查詢。內容會隨使用而變的頁面（首頁最近播放、音樂庫）
 * 可傳 refresh：其值改變、或頁面重開而答案已知時，都會在背景重新查詢，
 * 期間先顯示已知答案。
 */
export const useAsked = asking.useAsked
/** 接收 Spotify 的答案（spotifyAnswer），以提問時的 id 對應。 */
export const receiveAnswer = asking.receive

export function useAnswer<Q extends Question>(question: Q | null): Answers[Q['ask']] | null {
  return useAsked(question).answer
}

// 登入狀態一變，上一帳戶的東西一概不留：答案重新查詢，畫面回到起點。
useSpotify.subscribe((state, before) => {
  // 變成未登入（或啟動時發現未登入）：清走帳戶快取。
  if (state.signedIn === false && before.signedIn !== false) forgetKept()
  if (state.signedIn === before.signedIn || before.signedIn === null) return
  asking.clear()
  patch({
    playback: state.signedIn ? state.playback : null,
    nowPlaying: false,
    saved: {},
    recent: [],
    views: { home: [], search: [], library: [] },
  })
})

// ---- 導航 -----------------------------------------------------------------

/** 切換分頁；在已身處的分頁再按一次，回到該分頁的根頁（Spotify 的做法）。 */
export function openTab(tab: Tab): void {
  const { tab: current, views } = useSpotify.getState()
  if (current === tab) patch({ views: { ...views, [tab]: [] } })
  else patch({ tab })
}

type WithoutId<T> = T extends unknown ? Omit<T, 'id'> : never

export function openView(view: WithoutId<View>): void {
  const { tab, views } = useSpotify.getState()
  patch({ views: { ...views, [tab]: [...views[tab], { ...view, id: nextViewId++ } as View] } })
}

/** 按下卡片或列：開其頁面；若是歌曲則播放（自其專輯播起）。 */
export function openItem(item: SpotifyItem): void {
  if (item.kind === 'track') playSong(item)
  else if (item.kind === 'artist') openView({ kind: 'artist', uri: item.uri })
  else openView({ kind: 'collection', uri: item.uri })
}

export function goBack(): void {
  const { tab, views } = useSpotify.getState()
  patch({ views: { ...views, [tab]: views[tab].slice(0, -1) } })
}

/** 把搜尋選過的項目記入「最近搜尋」，去重並只留最新十項。 */
export function remember(item: SpotifyItem): void {
  const others = useSpotify.getState().recent.filter((entry) => entry.uri !== item.uri)
  patch({ recent: [item, ...others].slice(0, 10) })
}

export function forget(uri: string): void {
  patch({ recent: useSpotify.getState().recent.filter((entry) => entry.uri !== uri) })
}

// ---- 播放進度與現播歌曲 ---------------------------------------------------

/** 現播歌曲已播的秒數。 */
export function positionOf(playback: Playback, now = performance.now()): number {
  // now 可能是時鐘在歌曲自身時刻之前的一跳（暫停後續播）：不早於起點計，
  // 與共用媒體時鐘的做法一致。
  const elapsed = playback.playing ? Math.max(0, now - playback.at) / 1000 : 0
  const position = playback.position + elapsed
  return Math.min(position, playback.tracks[playback.index]?.duration ?? 0)
}

export function currentTrack(playback: Playback | null): SpotifyTrack | null {
  return playback?.tracks[playback.index] ?? null
}

/** 播放是否進行中：本機播放以頁內播放器即時回報為準（回報過之後），其他裝置以 Spotify 說法為準。 */
function isPlayingNow(playback: Playback): boolean {
  const local = useSpotify.getState().playing
  return playback.here && local !== null ? local : playback.playing
}

/**
 * 已要求播放：若 Spotify 未能在時限內回報正在播放，
 * 便停止顯示播放中，並計入 unplayed 向玩家表示播放不到。
 */
function awaitPlaybackConfirmation(): void {
  clearTimeout(playConfirmTimer)
  playConfirmTimer = setTimeout(() => {
    const { playback, unplayed } = useSpotify.getState()
    const now = performance.now()
    patch({
      playback: playback
        ? { ...playback, playing: false, position: positionOf(playback, now), at: now }
        : null,
      unplayed: unplayed + 1,
    })
  }, PLAY_CONFIRM_MS)
}

function contextOf(item: SpotifyItem): PlayContext {
  return { uri: item.uri, name: item.name, kind: item.kind === 'track' ? 'album' : item.kind }
}

// ---- 開始播放 -------------------------------------------------------------

/**
 * 播放播放清單／專輯／藝人的歌曲，由 index 開始；
 * index 為 null 表示由頭播起，隨機模式下則任意一首。
 */
export function playFrom(context: SpotifyItem, tracks: SpotifyTrack[], index: number | null): void {
  if (tracks.length === 0) return
  // 登入提示旁的封面：指定歌曲時用該曲封面，藝人與按讚歌曲用其本身。
  const chosen = index !== null ? tracks[index] : undefined
  const cover = chosen ? { ...context, image: chosen.image, color: chosen.color } : context
  const promptCover = context.kind === 'artist' || context.kind === 'liked' ? context : cover
  if (!requireSignedIn({ reason: 'play', cover: promptCover })) return

  const previous = useSpotify.getState().playback
  const shuffle = previous?.shuffle ?? false
  const inHost = isInHost()
  const start = index ?? (shuffle && !inHost ? Math.floor(Math.random() * tracks.length) : 0)
  if (inHost) {
    spotify({
      action: 'play',
      context: context.uri,
      track: index === null ? undefined : tracks[index].uri,
    })
    awaitPlaybackConfirmation()
  }
  patch({
    playback: {
      context: contextOf(context),
      // 宿主模式只保留由起點起的佇列；預覽保留全表以便跳歌。
      tracks: inHost ? tracks.slice(start) : tracks,
      index: inHost ? 0 : start,
      playing: true,
      position: 0,
      at: performance.now(),
      shuffle,
      repeat: previous?.repeat ?? 'off',
      volume: previous?.volume ?? (inHost ? null : PREVIEW_VOLUME),
      here: true,
      direction: 1,
    },
  })
}

/** 單獨一首歌（首頁卡片、搜尋結果）：自其專輯由該曲播起。 */
export function playSong(song: SpotifyItem): void {
  if (!requireSignedIn({ reason: 'play', cover: song })) return
  const album = song.context ?? ''
  if (isInHost()) {
    spotify({ action: 'play', context: album || song.uri, track: song.uri })
    awaitPlaybackConfirmation()
    return
  }
  // 預覽：先取專輯頁，再由該曲位置播起；查詢失敗便不做事。
  ask({ ask: 'collection', uri: album }).then(
    (page) => {
      const at = page.tracks.findIndex((track) => track.uri === song.uri)
      playFrom(page.item, page.tracks, Math.max(0, at))
    },
    () => {},
  )
}

/** 播放／暫停現播內容；若按下的是未在播的頁面，則改播該頁。 */
export function playOrPause(context?: SpotifyItem, tracks?: SpotifyTrack[]): void {
  const { playback } = useSpotify.getState()
  if (context && tracks && playback?.context?.uri !== context.uri) {
    playFrom(context, tracks, null)
    return
  }
  if (!playback) return
  const playing = isPlayingNow(playback)
  if (isInHost()) {
    spotify({ action: playing ? 'pause' : 'play' })
    if (!playing) awaitPlaybackConfirmation()
  }
  const now = performance.now()
  patchPlayback({ playing: !playing, position: positionOf(playback, now), at: now })
}

// ---- 跳歌與佇列 -----------------------------------------------------------

/**
 * 下一首或上一首（上一首在歌曲首數秒內才是真的上一首，之後是回到本曲開頭）。
 * 預覽模式由 app 自行決定：隨機時任意另一首；播完最後一首，
 * 只有重複模式才回到第一首。
 */
export function skip(direction: 1 | -1): void {
  const { playback } = useSpotify.getState()
  if (!playback) return
  const now = performance.now()
  if (isInHost()) {
    lastSkip = { direction, at: now }
    spotify({ action: direction === 1 ? 'next' : 'previous' })
    return
  }
  if (direction === -1 && positionOf(playback, now) > 3) {
    patchPlayback({ position: 0, at: now })
    return
  }
  const count = playback.tracks.length
  let index = playback.index + direction
  if (playback.shuffle && direction === 1 && count > 1) {
    index = (playback.index + 1 + Math.floor(Math.random() * (count - 1))) % count
  }
  if (index >= count) {
    if (playback.repeat === 'off') {
      patchPlayback({ index: 0, playing: false, position: 0, at: now })
      return
    }
    index = 0
  }
  patchPlayback({ index: Math.max(0, index), position: 0, at: now, direction })
}

/** 按下佇列中 offset 首之後的歌：由該曲播起。 */
export function jumpTo(offset: number): void {
  const { playback } = useSpotify.getState()
  const song = playback?.tracks[playback.index + offset]
  if (!playback || !song) return
  if (isInHost()) {
    if (playback.context) {
      spotify({ action: 'play', context: playback.context.uri, track: song.uri })
    } else {
      // 來源不明時無從指定，只能逐首跳過去。
      for (let i = 0; i < offset; i++) spotify({ action: 'next' })
    }
    patchPlayback({
      tracks: playback.tracks.slice(playback.index + offset),
      index: 0,
      position: 0,
      at: performance.now(),
      direction: 1,
    })
    return
  }
  patchPlayback({ index: playback.index + offset, position: 0, at: performance.now(), direction: 1 })
}

/** 預覽歌曲播完：重複單曲則重播本曲，否則下一首。 */
function previewSongEnded(): void {
  const { playback } = useSpotify.getState()
  if (!playback) return
  if (playback.repeat === 'one') patchPlayback({ position: 0, at: performance.now() })
  else skip(1)
}

// ---- 音量 -----------------------------------------------------------------

/** 上次在本機設定的音量（0 至 1）；沒有紀錄或儲存被封鎖時為 null。 */
function storedVolume(): number | null {
  try {
    const raw = localStorage.getItem(VOLUME_KEY)
    const volume = raw === null ? NaN : Number(raw)
    return Number.isFinite(volume) ? Math.min(1, Math.max(0, volume)) : null
  } catch {
    return null
  }
}

/**
 * 設定播放裝置音量（0 至 1）：拖動時即時顯示，每秒只送往 Spotify 數次
 * （放手時 done=true 必送最後一次），並存起供下次交還。
 * 網頁播放器本身不記音量，每次啟動都回到其預設，故由此保存。
 */
export function setVolume(share: number, done = false): void {
  const volume = Math.min(1, Math.max(0, share))
  patchPlayback({ volume })
  // 已親手設定，不再需要交還舊值。
  volumeAwaitingRestore = false
  try {
    localStorage.setItem(VOLUME_KEY, String(volume))
  } catch {
    // 儲存被封鎖：不保存，維持舊行為。
  }
  if (!isInHost()) return
  const now = performance.now()
  if (!done && now - lastVolumeSentAt < VOLUME_SEND_GAP_MS) return
  lastVolumeSentAt = now
  spotify({ action: 'volume', percent: Math.round(volume * 100) })
}

// ---- 進度、隨機、重複 -----------------------------------------------------

export function seek(seconds: number): void {
  const target = Math.max(0, seconds)
  if (isInHost()) spotify({ action: 'seek', seconds: target })
  patchPlayback({ position: target, at: performance.now() })
}

export function toggleShuffle(): void {
  const { playback } = useSpotify.getState()
  if (!playback) return
  if (isInHost()) spotify({ action: 'shuffle', on: !playback.shuffle })
  patchPlayback({ shuffle: !playback.shuffle })
}

/** 依 Spotify 的次序循環：關閉 → 全部重複 → 單曲重複 → 關閉。 */
export function cycleRepeat(): void {
  const { playback } = useSpotify.getState()
  if (!playback) return
  const repeat: Repeat = playback.repeat === 'off' ? 'all' : playback.repeat === 'all' ? 'one' : 'off'
  if (isInHost()) spotify({ action: 'repeat', mode: repeat })
  patchPlayback({ repeat })
}

// ---- 宿主回報 -------------------------------------------------------------

/**
 * 網頁播放器回報登入狀態與頁內播放狀態（spotify 訊息）：
 * 本機播放顯示即時跟隨。
 */
export function receiveState(signedIn: boolean | null, playing: boolean | null, signingIn: boolean): void {
  patch({ signedIn, playing, signingIn })
  const { playback } = useSpotify.getState()
  if (!playback?.here || playing === null || playback.playing === playing) return
  if (playing) clearTimeout(playConfirmTimer)
  const now = performance.now()
  patchPlayback({ playing, position: positionOf(playback, now), at: now })
}

/** Spotify 回報現正播放的內容（spotifyPlayback 訊息）：app 跟隨之。 */
export function receivePlayback(reported: SpotifyPlayback | null): void {
  if (!reported?.track) {
    patch({ playback: null, nowPlaying: false })
    return
  }
  const previous = useSpotify.getState().playback
  const previousTrack = currentTrack(previous)
  const now = performance.now()
  const sameTrack = previousTrack?.uri === reported.track.uri
  // 封面滑動方向：剛按過上一首便向後，否則向前；同一首歌維持原方向。
  const pressedBack = lastSkip?.direction === -1 && now - lastSkip.at < SKIP_DIRECTION_MS
  const direction: 1 | -1 = sameTrack ? (previous?.direction ?? 1) : pressedBack ? -1 : 1
  if (!sameTrack) lastSkip = null

  // 本機播放與否以頁內播放器即時回報為準，伺服器說法較遲。
  const local = useSpotify.getState().playing
  const playing = reported.here !== false && local !== null ? local : reported.playing
  if (playing) clearTimeout(playConfirmTimer)

  // 新來源開始播放：待 Spotify 計算在內後，重新查詢首頁「最近播放」。
  const source = reported.context?.uri ?? reported.track.uri
  if (playing && source !== lastPlayedSource) {
    lastPlayedSource = source
    clearTimeout(recentRefreshTimer)
    recentRefreshTimer = setTimeout(
      () => patch({ played: useSpotify.getState().played + 1 }),
      RECENT_REFRESH_MS,
    )
  }

  const context = reported.context
  patch({
    playback: {
      context: context
        ? { ...context, kind: context.kind === 'track' ? 'album' : context.kind }
        : null,
      tracks: [reported.track, ...reported.next],
      index: 0,
      playing,
      position: reported.position,
      at: now,
      shuffle: reported.shuffle,
      repeat: reported.repeat,
      volume: reported.volume,
      here: reported.here ?? true,
      direction,
    },
  })

  // 把上次存起的音量交還給剛啟動的本機播放器（只交還本機，
  // 其他裝置如手機的音量是它自己的事）。
  if (volumeAwaitingRestore && reported.here !== false && reported.volume !== null) {
    volumeAwaitingRestore = false
    const kept = storedVolume()
    if (kept !== null && Math.abs(kept - reported.volume) > 0.005) setVolume(kept, true)
  }
}

// ---- 提示訊息與收藏 -------------------------------------------------------

export function showToast(text: string): void {
  clearTimeout(toastTimer)
  patch({ toast: { text, id: ++toastCounter } })
  toastTimer = setTimeout(() => patch({ toast: null }), TOAST_MS)
}

/** 歌曲是否在按讚歌曲、頁面是否在音樂庫：本節階段改動過的以改動為準，否則以 Spotify 說法為準。 */
export function useSaved(uri: string, said: boolean | undefined): boolean {
  return useSpotify((state) => state.saved[uri] ?? said ?? false)
}

/** 加入或移出按讚歌曲／音樂庫，並顯示相應提示。 */
export function toggleSaved(uri: string, saved: boolean, words: { added: string; removed: string }): void {
  if (!requireSignedIn({ reason: 'save', cover: null })) return
  if (isInHost()) spotify({ action: 'save', uri, on: !saved })
  patch({ saved: { ...useSpotify.getState().saved, [uri]: !saved } })
  showToast(saved ? words.removed : words.added)
}

/** 建立播放清單（音樂庫第一張卡）：未登入時提示先登入。 */
export function createPlaylist(): void {
  requireSignedIn({ reason: 'playlist', cover: null })
}

// ---- 儀表板媒體來源 -------------------------------------------------------

/**
 * 現播內容作為儀表板「正在播放」的媒體來源（與 Apple Music、YouTube Music 同格式），
 * 連同封面；沒有播放時為 null。
 */
export function useSpotifySource(): { source: MediaSource; artwork: string | null } | null {
  const playback = useSpotify((state) => state.playback)
  return useMemo(() => {
    const track = currentTrack(playback)
    if (!playback || !track) return null
    return {
      source: {
        id: 'westplay-spotify',
        service: 'spotify',
        title: track.name,
        artist: track.artists.map((artist) => artist.name).join(', '),
        album: track.album.name,
        artwork: null,
        status: playback.playing ? 'playing' : 'paused',
        // 以 Unix 時間給出進度時刻，儀表板由此繼續推進。
        positionMs: playback.position * 1000,
        positionAt: Math.round(performance.timeOrigin + playback.at),
        durationMs: track.duration * 1000,
        controls: { playPause: true, next: true, previous: true, shuffle: true, repeat: true },
        shuffle: playback.shuffle,
        repeat: playback.repeat === 'one' ? 'track' : playback.repeat === 'all' ? 'list' : 'off',
      },
      artwork: track.image,
    }
  }, [playback])
}

// ---- 本機播放控制（供隨遊戲暫停等聯動） -----------------------------------

/** 音樂是否正在本程式內播放（非其他裝置），以頁內播放器回報為準。 */
export function playingHere(): boolean {
  const { playback } = useSpotify.getState()
  return Boolean(playback?.here && isPlayingNow(playback))
}

/** 暫停本機播放（離開遊戲、切走視窗、車輛斷電時）。 */
export function pauseHere(): void {
  const { playback } = useSpotify.getState()
  if (!playback?.here) return
  const now = performance.now()
  if (isInHost()) spotify({ action: 'pause' })
  patchPlayback({ playing: false, position: positionOf(playback, now), at: now })
}

/**
 * 恢復本機播放（回到遊戲時）。不論畫面顯示如何都照樣要求頁面播放，
 * 頁內播放器若已在播便不會重複開始。
 */
export function resumeHere(): void {
  const { playback } = useSpotify.getState()
  if (!playback?.here) return
  if (isInHost()) {
    spotify({ action: 'play' })
    awaitPlaybackConfirmation()
  }
  patchPlayback({ playing: true, at: performance.now() })
}

// ---- 頁面生命週期 hooks ---------------------------------------------------

/** 目前時刻（performance.now()）；running 時每四分一秒更新一次，供歌曲時間顯示。 */
export function useNow(running: boolean): number {
  const [now, setNow] = useState(() => performance.now())
  useEffect(() => {
    if (!running) return
    const timer = setInterval(() => setNow(performance.now()), 250)
    return () => clearInterval(timer)
  }, [running])
  return now
}

/** app 開啟期間：啟動隱藏的 Spotify 網頁播放器，令其回報登入狀態。 */
export function useWebPlayer(): void {
  useEffect(() => {
    if (!isInHost()) return
    // 預備把存起的音量交還給它（見 receivePlayback）。
    volumeAwaitingRestore = true
    spotify({ action: 'start' })
  }, [])
}

/**
 * app 在一般瀏覽器開啟期間：預覽歌曲播完自動接下一首
 * （在宿主內 Spotify 會自行續播）。
 */
export function useSongsEnd(): void {
  const playing = useSpotify((state) => state.playback?.playing ?? false)
  useEffect(() => {
    if (!playing || isInHost()) return
    const timer = setInterval(() => {
      const { playback } = useSpotify.getState()
      const track = currentTrack(playback)
      if (playback && track && positionOf(playback) >= track.duration) previewSongEnded()
    }, 400)
    return () => clearInterval(timer)
  }, [playing])
}
