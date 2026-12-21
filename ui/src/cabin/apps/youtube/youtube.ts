import { create } from 'zustand'
import { createJSONStorage, persist } from 'zustand/middleware'
import {
  isInHost,
  postToHost,
  type YouTubeAnswer,
  type YouTubeChannel,
  type YouTubeCommand,
  type YouTubePlaylist,
  type YouTubeState,
  type YouTubeVideo,
} from '../../../shared/host'
import { whenTransitionEnds } from '../../state/launch'
import { type Account, keptAccount } from './account'
import { follow, type Loading } from './follow'
import { previewAnswer } from './preview'

/**
 * YouTube 應用的狀態層。真正的播放器在主機程序內、藏在頁面之下，這裡只
 * 保存主機回報的播放狀態、介面導覽（首頁之上疊的頁面、全螢幕播放器）、
 * 跨影片共用的偏好（音量、字幕、畫質、倍速），以及本機保留的搜尋與
 * 觀看記錄——未登入時 YouTube 沒有首頁，首頁內容靠這些記錄組成。
 */
interface YouTubeStore {
  // 主機回報的播放狀態與收到回報的時刻（performance.now()），供進度推算。
  state: YouTubeState | null
  stateAt: number
  /** 最後開啟的影片；主機尚未載入或已結束時，畫面仍以它為準。 */
  current: YouTubeVideo | null
  /** 全螢幕播放器是否開啟。 */
  open: boolean
  /** 離開時播放器仍開著：下次進 YouTube 直接回到播放器。 */
  returnToPlayer: boolean
  /** 由「回到播放器」開啟時，側欄先停留片刻再退開。 */
  holdSidebar: boolean
  /** 疊在首頁之上的頁面，最後一個是正在顯示的。 */
  views: View[]
  /** 目前影片的「接下來播放」；主機未回覆前為 null。 */
  upNext: YouTubeVideo[] | null
  /** 播放清單佇列：存在時上下片與自動續播都走清單順序，不走接下來播放。 */
  queue: Queue | null
  /** 所有影片共用的字幕軌（記住上次選的語言），null 為關閉。 */
  captions: string | null
  /** 所有影片共用的畫質上限，auto 為交給 YouTube 決定。 */
  quality: string
  /** 倍速；只在本次運行內保留，不寫入本機儲存。 */
  rate: number
  /** 搜尋記錄，最新在前。 */
  searches: string[]
  /** 觀看記錄與進度，最新在前，供「繼續觀看」。 */
  watched: Watched[]
  /** 音量 0–100 與靜音狀態；靜音時保留原音量供取消靜音時還原。 */
  volume: number
  muted: boolean
  /** 登入狀態與頭像（主機回報；null 為尚不知道）。 */
  account: Account | null
  /** Google 登入視窗是否已在電腦桌面開啟。 */
  signingIn: boolean
  /** 全螢幕以外讓影片透出頁面的開孔位置（正在播放小圖），以 CarPlay 區域像素計。 */
  hole: Hole | null
}

/** CarPlay 區域內的一個圓角矩形開孔，以 CSS 像素計。 */
export interface Hole {
  x: number
  y: number
  width: number
  height: number
  radius: number
  /** 上方兩角的圓角；與 radius 不同時才填（例如 Safari 頁面在工具列下為直角）。 */
  top?: number
}

/** 播放中的清單：已取得的影片與向主機索取下一頁的權杖。 */
export interface Queue {
  playlist: string
  title: string
  videos: YouTubeVideo[]
  more: string | null
}

export interface Watched {
  video: YouTubeVideo
  /** 已看秒數與總長度。 */
  time: number
  duration: number
}

/** YouTube 畫質等級，由低至高（highres 為 4K 以上）。 */
export const QUALITIES = [
  'tiny',
  'small',
  'medium',
  'large',
  'hd720',
  'hd1080',
  'hd1440',
  'hd2160',
  'hd2880',
  'highres',
]

// 各類本機記錄的保留上限。
const KEEP = { searches: 8, watched: 24 } as const

// ---- 本機保存資料的清理：舊版本留下的或被改過的，只取形狀正確的 ----

const cleanSearches = (value: unknown): string[] =>
  Array.isArray(value) ? value.filter((item): item is string => typeof item === 'string').slice(0, KEEP.searches) : []

const cleanWatched = (value: unknown): Watched[] =>
  Array.isArray(value) ? value.filter((item) => typeof item?.video?.video === 'string').slice(0, KEEP.watched) : []

const cleanVolume = (value: unknown): number =>
  typeof value === 'number' && value >= 0 && value <= 100 ? Math.round(value) : 100

const cleanCaptions = (value: unknown): string | null =>
  typeof value === 'string' && /^[\w.-]{1,64}$/.test(value) ? value : null

const cleanQuality = (value: unknown): string =>
  typeof value === 'string' && (value === 'auto' || QUALITIES.includes(value)) ? value : 'auto'

function initialStore(): YouTubeStore {
  return {
    state: null,
    stateAt: 0,
    current: null,
    open: false,
    returnToPlayer: false,
    holdSidebar: false,
    views: [],
    upNext: null,
    queue: null,
    captions: null,
    quality: 'auto',
    rate: 1,
    searches: [],
    watched: [],
    volume: 100,
    muted: false,
    // 一般瀏覽器預覽沒有主機可問，預設為未登入。
    account: isInHost() ? null : { signedIn: false, avatar: null },
    signingIn: false,
    hole: null,
  }
}

export const useYouTube = create<YouTubeStore>()(
  persist(initialStore, {
    name: 'westplay.youtube',
    version: 1,
    storage: createJSONStorage(() => localStorage),
    // 只保存跨次運行有意義的欄位；帳戶一併保存，讓啟動畫面不必等主機回報
    // （主機回報後即取代，登出時亦會更新）。
    partialize: (store) => ({
      searches: store.searches,
      watched: store.watched,
      volume: store.volume,
      muted: store.muted,
      captions: store.captions,
      quality: store.quality,
      account: store.account,
    }),
    merge: (stored, current) => {
      const saved = (stored ?? {}) as Partial<YouTubeStore>
      return {
        ...current,
        searches: cleanSearches(saved.searches),
        watched: cleanWatched(saved.watched),
        volume: cleanVolume(saved.volume),
        muted: saved.muted === true,
        captions: cleanCaptions(saved.captions),
        quality: cleanQuality(saved.quality),
        account: keptAccount(saved.account) ?? current.account,
      }
    },
  }),
)

// ---- 與主機往返 ----

/** 畫面放置（show）指令的累計次數，用來判斷離開播放器後是否有人重新放置過。 */
let placements = 0

/** 向主機的 YouTube 播放器下指令。 */
export function command(command: YouTubeCommand): void {
  if (command.action === 'show') placements++
  postToHost({ type: 'youtube', command })
}

/** 向 YouTube 查詢的問題種類。 */
export type Question =
  | { action: 'search'; query: string; more?: string; filter?: 'channels' | 'playlists' }
  | { action: 'suggest'; query: string }
  | { action: 'related'; video: string }
  | { action: 'feed'; which: 'home' | 'subscriptions'; more?: string }
  | { action: 'channel'; channel: string; more?: string }
  | { action: 'subscribe'; channel: string; on: boolean }
  | { action: 'playlist'; playlist: string; more?: string }

/** 搜尋結果的篩選：全部、只看頻道、只看播放清單。 */
export type SearchFilter = 'all' | 'channels' | 'playlists'

/** 疊在首頁之上的頁面；id 每次開啟都不同，供介面辨認新頁。 */
export type View =
  | { kind: 'results'; query: string; filter: SearchFilter; id: number }
  | { kind: 'channel'; channel: Pick<YouTubeChannel, 'channel' | 'name'> & Partial<YouTubeChannel>; id: number }
  | { kind: 'playlist'; playlist: KnownPlaylist; id: number }

/** 開啟播放清單頁前已知的資料（至少編號與標題）。 */
export type KnownPlaylist = Pick<YouTubePlaylist, 'playlist' | 'title'> & Partial<YouTubePlaylist>

// ---- 頁面堆疊 ----

let viewSequence = 0

function pushView(view: View, replaceTopResults = false): void {
  useYouTube.setState((store) => {
    const top = store.views.at(-1)
    const base = replaceTopResults && top?.kind === 'results' ? store.views.slice(0, -1) : store.views
    return { views: [...base, view] }
  })
}

/** 開啟搜尋結果頁；若目前正顯示結果頁，新結果直接取代它，不疊加。 */
export function openResults(query: string, filter: SearchFilter = 'all'): void {
  pushView({ kind: 'results', query, filter, id: ++viewSequence }, true)
}

/** 開啟播放清單頁。 */
export function openPlaylist(playlist: KnownPlaylist): void {
  pushView({ kind: 'playlist', playlist, id: ++viewSequence })
}

/** 開啟頻道頁。 */
export function openChannel(channel: View & { kind: 'channel' } extends { channel: infer C } ? C : never): void {
  pushView({ kind: 'channel', channel, id: ++viewSequence })
}

/** 返回上一頁。 */
export function goBack(): void {
  useYouTube.setState((store) => ({ views: store.views.slice(0, -1) }))
}

/** 直接回到首頁，清空頁面堆疊。 */
export function goHome(): void {
  useYouTube.setState({ views: [] })
}

// ---- 查詢與回覆配對 ----

const ANSWER_TIMEOUT_MS = 20_000
let questionSequence = 0
const awaiting = new Map<number, (answer: YouTubeAnswer) => void>()

/**
 * 向主機內的 YouTube 頁面查詢；逾時未回覆則以 failed 結案。
 * 一般瀏覽器預覽沒有主機，改由假資料回應。
 */
export function ask(question: Question): Promise<YouTubeAnswer> {
  if (!isInHost()) return previewAnswer(question)
  const id = ++questionSequence
  return new Promise((resolve) => {
    const settle = (answer: YouTubeAnswer): void => {
      clearTimeout(timer)
      awaiting.delete(id)
      resolve(answer)
    }
    const timer = setTimeout(() => settle({ failed: true }), ANSWER_TIMEOUT_MS)
    awaiting.set(id, settle)
    command({ ...question, id })
  })
}

/** 主機回覆某次查詢時呼叫；找不到等待者（已逾時）就忽略。 */
export function receiveAnswer(id: number, answer: YouTubeAnswer): void {
  awaiting.get(id)?.(answer)
}

// ---- 主機播放狀態的跟隨 ----

/** 已點播但主機尚未回報的那支影片。 */
let pending: Loading | null = null
/** 頁面載入後是否已收到過主機回報。 */
let heardReport = false

/**
 * 接收主機回報的播放狀態。主機比頁面長壽，畫面顯示以它為準：
 * 點播等待期內保留畫面、頁面重載後還原正在播的影片、主機停止時清除。
 */
export function receiveState(state: YouTubeState | null): void {
  const now = performance.now()
  const wasOpen = useYouTube.getState().open
  useYouTube.setState({ state, stateAt: now })

  const shown = useYouTube.getState().current?.video ?? null
  const verdict = follow(shown, state?.video ?? null, pending, now)
  pending = verdict.loading
  if (verdict.shown === 'clear') {
    useYouTube.setState({ current: null, open: false, upNext: null, queue: null })
  } else if (verdict.shown === 'restore' && state?.video) {
    restoreCurrent(state)
  }

  // 頁面剛載入而主機已在播：畫面還蓋在頁面之下，先收起，避免透出。
  if (state && !heardReport && !wasOpen) command({ action: 'hide' })
  heardReport = state !== null

  // 記錄觀看進度供「繼續觀看」；直播沒有進度可言。
  const { current } = useYouTube.getState()
  if (state && current && state.video === current.video && !state.live && state.duration > 0) {
    noteProgress(current, state.time, state.duration)
  }
}

/** 還原主機正在播的影片：曾在本機看過就用當時的資料，否則以回報內容拼湊。 */
function restoreCurrent(state: YouTubeState): void {
  const video = state.video as string
  const known = useYouTube.getState().watched.find((entry) => entry.video.video === video)?.video
  useYouTube.setState({
    current: known ?? {
      video,
      title: state.title,
      channel: state.author,
      avatar: null,
      thumbnail: `https://i.ytimg.com/vi/${video}/hqdefault.jpg`,
      duration: '',
      views: '',
      age: '',
      live: state.live,
    },
    upNext: null,
  })
  loadUpNext(video)
}

/** 取得某支影片的「接下來播放」；回覆時若已換片就丟棄，並剔除影片本身。 */
function loadUpNext(video: string): void {
  void ask({ action: 'related', video }).then((answer) => {
    if (useYouTube.getState().current?.video !== video) return
    useYouTube.setState({ upNext: (answer.videos ?? []).filter((item) => item.video !== video) })
  })
}

// 進度寫入節流：主機回報頻繁，每五秒落盤一次已足夠。
const PROGRESS_INTERVAL_MS = 5000
let progressWrittenAt = 0

function noteProgress(video: YouTubeVideo, time: number, duration: number): void {
  const now = Date.now()
  if (now - progressWrittenAt < PROGRESS_INTERVAL_MS) return
  progressWrittenAt = now
  useYouTube.setState((store) => ({
    watched: store.watched.map((entry) => (entry.video.video === video.video ? { ...entry, time, duration } : entry)),
  }))
}

// ---- 跨影片偏好 ----

/** 設定 YouTube 回應所用的語言（跟隨駕駛室語言）。 */
export function setLanguage(code: string): void {
  command({ action: 'language', code })
}

/** 播放器實際應有的音量：靜音時為零。 */
function audibleVolume(): number {
  const { volume, muted } = useYouTube.getState()
  return muted ? 0 : volume
}

/** 設定所有影片的音量；調高至零以上即解除靜音，調到零即靜音。 */
export function setVolume(percent: number): void {
  const volume = Math.round(Math.min(100, Math.max(0, percent)))
  useYouTube.setState({ volume, muted: volume === 0 })
  command({ action: 'volume', percent: volume })
}

/** 切換靜音；原本音量為零時，取消靜音會回到可聽的音量。 */
export function toggleMute(): void {
  const { muted, volume } = useYouTube.getState()
  useYouTube.setState({ muted: !muted, volume: muted && volume === 0 ? 50 : volume })
  command({ action: 'volume', percent: audibleVolume() })
}

/** 字幕軌：套用到正在播的影片，之後的影片沿用同一語言；null 為關閉。 */
export function setCaptions(track: string | null): void {
  useYouTube.setState({ captions: track })
  command({ action: 'captions', track })
}

/** 倍速：套用到正在播與之後的影片。 */
export function setRate(rate: number): void {
  useYouTube.setState({ rate })
  command({ action: 'rate', rate })
}

/** 切換目前影片的音軌（配音或原聲）。 */
export function setAudioTrack(id: string): void {
  command({ action: 'audioTrack', id })
}

/** YouTube 的「穩定音量」開關，由播放器自行保留。 */
export function setStableVolume(on: boolean): void {
  command({ action: 'stableVolume', on })
}

/** YouTube 的「人聲增強」開關，由播放器自行保留。 */
export function setVoiceBoost(on: boolean): void {
  command({ action: 'voiceBoost', on })
}

/** 畫質上限：套用到所有影片，auto 為交給 YouTube 決定。 */
export function setQuality(quality: string): void {
  useYouTube.setState({ quality })
  command({ action: 'quality', quality })
}

// ---- 播放與佇列 ----

/** 點播前先把共用偏好送給播放器，避免新影片以 YouTube 預設值開播。 */
function applyPreferences(): void {
  const { captions, quality, rate } = useYouTube.getState()
  const settings: YouTubeCommand[] = [
    { action: 'volume', percent: audibleVolume() },
    { action: 'captions', track: captions },
    { action: 'quality', quality },
    { action: 'rate', rate },
  ]
  for (const setting of settings) command(setting)
}

/**
 * 播放一支影片，預設開啟全螢幕播放器。曾看過且不在播放清單內時，
 * 從上次進度續播（太接近開頭或結尾則從頭播；清單內每支都從頭播）。
 * 傳入 queue 時以該清單為佇列；未傳入但影片屬於目前清單時沿用。
 */
export function play(video: YouTubeVideo, fullScreen = true, queue?: Queue): void {
  const previous = useYouTube.getState().watched.find((entry) => entry.video.video === video.video)
  useYouTube.setState((store) => ({
    current: video,
    open: fullScreen || store.open,
    upNext: null,
    queue: queue ?? (store.queue?.videos.some((item) => item.video === video.video) ? store.queue : null),
    watched: [
      { video, time: previous?.time ?? 0, duration: previous?.duration ?? 0 },
      ...store.watched.filter((entry) => entry.video.video !== video.video),
    ].slice(0, KEEP.watched),
  }))
  pending = { video: video.video, at: performance.now() }

  applyPreferences()
  const resumable =
    !useYouTube.getState().queue &&
    previous !== undefined &&
    previous.time > 10 &&
    previous.duration - previous.time > 30
  command(
    resumable ? { action: 'load', video: video.video, start: previous.time } : { action: 'load', video: video.video },
  )

  if (useYouTube.getState().queue) extendQueue()
  else loadUpNext(video.video)
}

/** 播放清單接近已取得的尾端時，預先向主機索取下一頁並去重併入。 */
function extendQueue(): void {
  const { queue, current } = useYouTube.getState()
  if (!queue?.more || !current) return
  const at = queue.videos.findIndex((item) => item.video === current.video)
  if (at < queue.videos.length - 3) return

  // 先消耗權杖，避免重複索取；失敗時把權杖放回，之後再試。
  const token = queue.more
  useYouTube.setState({ queue: { ...queue, more: null } })
  void ask({ action: 'playlist', playlist: queue.playlist, more: token }).then((answer) => {
    const latest = useYouTube.getState().queue
    if (latest?.playlist !== queue.playlist) return
    const known = new Set(latest.videos.map((item) => item.video))
    const fresh = (answer.videos ?? []).filter((item) => !known.has(item.video))
    useYouTube.setState({
      queue: { ...latest, videos: [...latest.videos, ...fresh], more: answer.failed ? token : (answer.more ?? null) },
    })
  })
}

/** 目前影片之後會播的清單：播放清單的後續，或「接下來播放」。 */
export function comingUp(store: Pick<YouTubeStore, 'queue' | 'upNext' | 'current'>): YouTubeVideo[] {
  if (!store.queue) return store.upNext ?? []
  const at = store.queue.videos.findIndex((item) => item.video === store.current?.video)
  return store.queue.videos.slice(at + 1)
}

/**
 * 下一支影片：清單模式取清單下一支（到尾即無）；否則取「接下來播放」
 * 中第一支不是最近剛看過的，全都剛看過時取第一支。
 */
export function nextVideo(): YouTubeVideo | null {
  const store = useYouTube.getState()
  if (store.queue) return comingUp(store)[0] ?? null
  const recent = new Set(store.watched.slice(0, 5).map((entry) => entry.video.video))
  const candidates = store.upNext ?? []
  return candidates.find((item) => !recent.has(item.video)) ?? candidates[0] ?? null
}

/** 上一支影片：清單模式取清單上一支，否則取觀看記錄中的前一支。 */
export function previousVideo(): YouTubeVideo | null {
  const { queue, current, watched } = useYouTube.getState()
  const at = queue?.videos.findIndex((item) => item.video === current?.video) ?? -1
  if (queue && at > 0) return queue.videos[at - 1]
  return watched[1]?.video ?? null
}

// ---- 播放器開關與畫面放置 ----

/**
 * 立即執行 place，並在影片位置可能改變時重複執行：CarPlay 區域大小變化
 * （原廠資訊列出現／消失、視窗縮放）或指定元素大小變化時。
 * 回傳停止監聽的函數。
 */
export function followArea(place: () => void, element?: Element): () => void {
  place()
  const observer = new ResizeObserver(() => place())
  const area = document.querySelector('.carplay')
  if (area) observer.observe(area)
  if (element) observer.observe(element)
  window.addEventListener('resize', place)
  return () => {
    observer.disconnect()
    window.removeEventListener('resize', place)
  }
}

/** 重新開啟全螢幕播放器；hold 為真時側欄先停留片刻再退開。 */
export function reopenPlayer(hold = false): void {
  if (useYouTube.getState().current) {
    useYouTube.setState({ open: true, returnToPlayer: false, holdSidebar: hold })
  }
}

/**
 * 離開全螢幕播放器前往其他畫面：影片繼續播，下次進 YouTube 回到播放器。
 * 轉場期間畫面先留著（新畫面淡入覆蓋其上），轉場結束後若無人重新放置
 * 過、播放器也未重開，才收起畫面。
 */
export function leavePlayer(): void {
  useYouTube.setState({ open: false, returnToPlayer: useYouTube.getState().current !== null, holdSidebar: false })
  const placedAtLeave = placements
  whenTransitionEnds(() => {
    if (placements === placedAtLeave && !useYouTube.getState().open) command({ action: 'hide' })
  })
}

/** 停止播放：關閉主機的 YouTube（下一支會重新啟動），畫面不再顯示任何影片。 */
export function stopVideo(): void {
  pending = null
  command({ action: 'close' })
  useYouTube.setState({ current: null, open: false, returnToPlayer: false, upNext: null, queue: null })
}

/** 關閉全螢幕播放器；影片繼續播，聲音保留。 */
export function closePlayer(): void {
  useYouTube.setState({ open: false, returnToPlayer: false, holdSidebar: false })
  command({ action: 'hide' })
}

// ---- 帳戶 ----

/** 在電腦桌面開啟 Google 登入視窗；預覽環境直接視為登入成功。 */
export function signIn(): void {
  command({ action: 'signIn' })
  if (!isInHost()) useYouTube.setState({ account: { signedIn: true, avatar: null } })
}

/** 登出 YouTube（主機清除其 Cookie）。 */
export function signOut(): void {
  command({ action: 'signOut' })
  useYouTube.setState({ account: { signedIn: false, avatar: null } })
}

// ---- 搜尋與觀看記錄 ----

/** 記住一次搜尋：最新在前、大小寫不分去重、只留最近幾筆。 */
export function rememberSearch(query: string): void {
  const trimmed = query.trim()
  if (!trimmed) return
  const folded = trimmed.toLocaleLowerCase()
  useYouTube.setState((store) => ({
    searches: [trimmed, ...store.searches.filter((item) => item.toLocaleLowerCase() !== folded)].slice(
      0,
      KEEP.searches,
    ),
  }))
}

/** 清空搜尋記錄。 */
export function clearSearches(): void {
  useYouTube.setState({ searches: [] })
}

/** 清空觀看記錄（繼續觀看）。 */
export function clearWatched(): void {
  useYouTube.setState({ watched: [] })
}

/** 移除單筆搜尋記錄（精確比對）。 */
export function forgetSearch(query: string): void {
  useYouTube.setState((store) => ({ searches: store.searches.filter((item) => item !== query) }))
}

// ---- 進度推算與快轉 ----

/** 目前播放位置（秒）：以主機最後回報為起點，播放中以時鐘往前推算。 */
export function positionNow(): number {
  const { state, stateAt } = useYouTube.getState()
  if (!state) return 0
  const elapsed = state.state === 1 ? Math.max(0, (performance.now() - stateAt) / 1000) : 0
  return state.time + elapsed
}

// 連續快轉時主機回報未必跟得上：短時間內以自己上次跳到的位置為起點累加。
const SEEK_MEMORY_MS = 1500
let lastSeek = { to: 0, at: -Infinity }

/** 把正在播的影片往前或往後跳指定秒數，不超出影片範圍；直播不適用。 */
export function seekBy(seconds: number): void {
  const { state } = useYouTube.getState()
  if (!state || state.live) return
  const now = performance.now()
  const from = now - lastSeek.at < SEEK_MEMORY_MS ? lastSeek.to : positionNow()
  const target = Math.max(0, from + seconds)
  const within = state.duration > 0 ? Math.min(target, state.duration - 1) : target
  lastSeek = { to: within, at: now }
  command({ action: 'seek', seconds: within })
}
