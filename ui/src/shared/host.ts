import type { CustomWallpaper, IconSet } from './customize'

/**
 * 駕駛室頁面與主機之間的訊息合約。
 *
 * 本檔只定義兩邊共用的資料形狀，以及頁面收發訊息的薄橋接層：
 * 主機經 WebView2 把遊戲與播放器狀態送進頁面，頁面則把操作要求送回主機。
 * 所有 type／action 字串都是與主機約定的協定值，不可自行改名。
 */

// ---------------------------------------------------------------------------
// 一、車輛與任務狀態
// ---------------------------------------------------------------------------

/** 遊戲即時遙測：位置、姿態、動力、導航與燈光等一幀快照。 */
export interface Telemetry {
  x: number
  y: number
  z: number
  /** 航向以圈為單位（0 至 1），0 為正北。 */
  heading: number
  pitch: number
  roll: number
  /** 車速（米／秒），倒車時為負。 */
  speed: number
  engineRpm: number
  gear: number
  displayedGear: number
  cruiseControlSpeed: number
  /** 燃油量（公升）。 */
  fuel: number
  /** 續航距離（公里）。 */
  fuelRange: number
  /** 導航剩餘距離（米）、時間（秒）與限速（米／秒，0 表示未知）。 */
  navigationDistance: number
  navigationTime: number
  navigationSpeedLimit: number
  /** 玩家自身遊戲時間：自第 0 日 00:00 起的分鐘數（第 0 日為星期一），任務時間以此為準。 */
  gameTime: number
  /** 聯機（Convoy）時段時間與玩家自身時間之差（遊戲分鐘）；不在聯機時為 0。 */
  multiplayerTimeOffset: number
  localScale: number
  dashboardBacklight: number
  electricEnabled: boolean
  engineEnabled: boolean
  parkingBrake: boolean
  lowBeam: boolean
  highBeam: boolean
  leftBlinker: boolean
  rightBlinker: boolean
  paused: boolean
}

/**
 * 車機時鐘顯示的時間（自第 0 日 00:00 起的分鐘數）。
 * 聯機時跟隨時段時間，再加上所在地時區的偏移（shift，分鐘）；
 * 但判斷任務是否遲到仍應使用 gameTime 本身。
 */
export function cabClock(telemetry: Telemetry, shift: number): number {
  const sessionDelta = telemetry.multiplayerTimeOffset || 0
  return telemetry.gameTime + sessionDelta + shift
}

/** 目前貨車的識別資料；顯示名稱已由遊戲本地化。 */
export interface TruckInfo {
  /** 品牌代號，例如 "daf"。 */
  brandId: string
  /** 品牌顯示名，例如 "DAF"。 */
  brand: string
  /** 車型代號，例如 "vehicle.daf.2021"。 */
  id: string
  /** 車型顯示名，例如 "XG+"。 */
  name: string
}

/** 目前任務資料；地名與公司名已由遊戲本地化。 */
export interface JobInfo {
  /** 是否有進行中的任務。 */
  active: boolean
  /** 貨物是否已上車（運送中）；否則為前往取貨途中。 */
  cargoLoaded: boolean
  /** 是否為特殊運輸（無公司）。 */
  special: boolean
  cargo: string
  /** 貨物重量（公斤）。 */
  cargoMass: number
  sourceCity: string
  sourceCompany: string
  destinationCity: string
  destinationCompany: string
  /** 交貨時限結束時刻，格式同 Telemetry.gameTime。 */
  deliveryTime: number
  plannedDistanceKm: number
  income: number
}

/** SDK 在無車時回報空字串；此守衛判斷是否真的有車。 */
export function hasTruck(truck: TruckInfo | null): truck is TruckInfo {
  return truck !== null && truck.brandId !== ''
}

/**
 * 玩家自訂按鍵的動作：音量步進、播放／暫停、亮度步進；
 * 長按音量鍵（兩秒）則跳至下一首／上一首（或回到本曲開頭）。
 */
export type KeybindAction =
  'volumeUp' | 'volumeDown' | 'playPause' | 'nextTrack' | 'previousTrack' | 'brightnessDown' | 'brightnessUp'

// ---------------------------------------------------------------------------
// 二、等化器
// ---------------------------------------------------------------------------

/** 三段音調控制（低／中／高），單位為分貝。 */
export interface Equalizer {
  bass: number
  mid: number
  treble: number
}

export const EQUALIZER_BANDS = ['bass', 'mid', 'treble'] as const satisfies readonly (keyof Equalizer)[]

/** 每段可調範圍的上限（分貝），下限為其相反數。 */
export const EQUALIZER_MOST = 6

/** 平坦曲線：三段皆不增減。 */
export const FLAT: Equalizer = { bass: 0, mid: 0, treble: 0 }

/** 把單段未知輸入收斂為範圍內的整數分貝；非有限數字一律作 0。 */
function clampBandValue(raw: unknown): number {
  if (typeof raw !== 'number' || !Number.isFinite(raw)) return 0
  return Math.max(-EQUALIZER_MOST, Math.min(EQUALIZER_MOST, Math.round(raw)))
}

/** 把主機送來的未知形狀整理成合法等化器設定，缺漏或不合法的段落作 0。 */
export function toEqualizer(value: unknown): Equalizer {
  const incoming = (value ?? {}) as Partial<Record<keyof Equalizer, unknown>>
  const result = {} as Equalizer
  for (const bandName of EQUALIZER_BANDS) {
    result[bandName] = clampBandValue(incoming[bandName])
  }
  return result
}

// ---------------------------------------------------------------------------
// 三、共用歌詞形狀（Spotify 與 Apple Music 共用）
// ---------------------------------------------------------------------------

/**
 * 一首歌的歌詞：逐行連同演唱時刻（synced 時為秒數，end 為 0 表示至下一行為止）、
 * 段落起點、來源、配色與是否由右至左書寫。lines 為空表示無歌詞。
 */
export interface Lyrics {
  synced: boolean
  lines: { start: number; end: number; text: string; stanza?: boolean }[]
  provider?: string
  writers?: string[]
  colors?: { background: string; text: string; highlight: string }
  rtl?: boolean
}

// ---------------------------------------------------------------------------
// 四、Spotify
// ---------------------------------------------------------------------------

export type SpotifyRepeat = 'off' | 'all' | 'one'

/**
 * 頁面要求 Spotify 網頁播放器執行的命令，由主機在隱藏狀態下代行：
 * 登入流程、查詢（以同一 id 回覆 spotifyAnswer）與播放控制。
 * play 帶 context 時播放該內容（可由 track 起），不帶則繼續播放。
 */
export type SpotifyCommand =
  | { action: 'start' }
  | { action: 'signIn' }
  | { action: 'signUp' }
  | { action: 'signOut' }
  | { action: 'ask'; id: number; question: SpotifyQuestion }
  | { action: 'play'; context?: string; track?: string }
  | { action: 'pause' }
  | { action: 'next' }
  | { action: 'previous' }
  | { action: 'seek'; seconds: number }
  /** 播放裝置自身的音量，0 至 100。 */
  | { action: 'volume'; percent: number }
  /** 車機淡出係數：頁面播放器音量乘以 level（0 至 1）。 */
  | { action: 'fade'; level: number }
  | { action: 'shuffle'; on: boolean }
  | { action: 'repeat'; mode: SpotifyRepeat }
  /** 加入（on）或移出 Liked Songs／Your Library。 */
  | { action: 'save'; uri: string; on: boolean }

/** 清單列、卡片或捷徑所顯示的一個項目。 */
export interface SpotifyItem {
  uri: string
  kind: 'playlist' | 'album' | 'artist' | 'show' | 'liked' | 'track'
  name: string
  /** 擁有人／藝人／出版者等副標來源；藝人本身為空字串。 */
  by: string
  description: string
  /** Liked Songs 的曲目數，列上以此取代擁有人。 */
  songs?: number
  image: string | null
  /** 封面主色，頁面與播放器以此暈染。 */
  color: string
  pinned?: boolean
  downloaded?: boolean
  /** 是否已在 Your Library（登入後由 Spotify 回報）。 */
  saved?: boolean
  /** 歌曲所屬專輯，作播放 context。 */
  context?: string
}

export interface SpotifyArtistName {
  uri: string
  name: string
}

export interface SpotifyTrack {
  uri: string
  name: string
  artists: SpotifyArtistName[]
  album: { uri: string; name: string }
  image: string | null
  color: string
  /** 長度（秒）。 */
  duration: number
  explicit: boolean
  /** 是否已在 Liked Songs（登入後由 Spotify 回報）。 */
  saved?: boolean
}

/** 播放清單或專輯頁。 */
export interface SpotifyCollection {
  item: SpotifyItem
  description: string
  /** 擁有人顯示名；專輯另有年份。 */
  owner: string
  year: number | null
  tracks: SpotifyTrack[]
  /** 尚有更多曲目時的續取憑證，查詢時以 more 帶回。 */
  more?: string
}

export interface SpotifyArtist {
  item: SpotifyItem
  listeners: number
  verified: boolean
  popular: SpotifyTrack[]
  releases: SpotifyItem[]
}

/** Spotify 首頁：分類標籤、捷徑與各個貨架。 */
export interface SpotifyHome {
  chips: { id: string; label: string }[]
  shortcuts: SpotifyItem[]
  /** 貨架清單；recent 標記 Recently played。 */
  sections: { title: string; items: SpotifyItem[]; recent?: boolean }[]
}

export interface SpotifyCategory {
  name: string
  color: string
  /** 斜置於角落的封面，如 Spotify 分類磚的樣式。 */
  cover: SpotifyItem | null
}

export interface SpotifyResults {
  top: SpotifyItem | null
  /** 首要結果為歌曲時的歌曲本體。 */
  topTrack: SpotifyTrack | null
  tracks: SpotifyTrack[]
  artists: SpotifyItem[]
  playlists: SpotifyItem[]
  albums: SpotifyItem[]
}

/** 向 Spotify 提出的查詢種類。 */
export type SpotifyQuestion =
  | { ask: 'home'; facet: string; signedIn: boolean }
  | { ask: 'lyrics'; uri: string }
  | { ask: 'library' }
  | { ask: 'browse' }
  | { ask: 'search'; query: string }
  | { ask: 'collection'; uri: string; more?: string }
  | { ask: 'artist'; uri: string }

/** 各查詢對應的答案形狀，以 ask 值為鍵。 */
export interface SpotifyAnswers {
  home: SpotifyHome
  library: SpotifyItem[]
  browse: SpotifyCategory[]
  search: SpotifyResults
  collection: SpotifyCollection
  artist: SpotifyArtist
  lyrics: Lyrics
}

/** Spotify 目前播放狀態；track 為 null 表示未播放。 */
export interface SpotifyPlayback {
  track: SpotifyTrack | null
  context: { uri: string; name: string; kind: SpotifyItem['kind'] } | null
  playing: boolean
  position: number
  duration: number
  shuffle: boolean
  repeat: SpotifyRepeat
  /** 播放裝置音量 0 至 1；null 表示無可設定音量的裝置。 */
  volume: number | null
  /** 是否在本機裝置播放（而非帳戶其他裝置）；缺漏時視為本機。 */
  here?: boolean
  next: SpotifyTrack[]
}

// ---------------------------------------------------------------------------
// 五、Apple Music
// ---------------------------------------------------------------------------

export type AppleMusicRepeat = 'off' | 'all' | 'one'
export type AppleMusicShelf = 'recent' | 'playlists' | 'artists' | 'albums' | 'songs'

/**
 * 頁面要求 Apple Music 網頁播放器執行的命令，由主機隱藏代行。
 * id 形如「類型:原 id」，例如 albums:1440…。
 */
export type AppleMusicCommand =
  | { action: 'start' }
  | { action: 'signIn' }
  | { action: 'signOut' }
  | { action: 'ask'; id: number; question: AppleMusicQuestion }
  /** 播放指定項目（id）或歌曲清單（songs，由 index 起）；兩者皆無則繼續播放。 */
  | { action: 'play'; id?: string; songs?: string[]; index?: number; shuffle?: boolean }
  | { action: 'pause' }
  | { action: 'next' }
  | { action: 'previous' }
  | { action: 'seek'; seconds: number }
  | { action: 'volume'; percent: number }
  | { action: 'shuffle'; on: boolean }
  | { action: 'repeat'; mode: AppleMusicRepeat }
  /** 跳至佇列中其後 offset 首。 */
  | { action: 'jump'; offset: number }
  | { action: 'favorite'; id: string; on: boolean }
  | { action: 'add'; id: string }

/** 卡片或清單列：類型、名稱、副標、編輯推薦語、封面與主色。 */
export interface AppleMusicItem {
  id: string
  /** folder 為資料庫播放清單的資料夾。 */
  kind: 'album' | 'playlist' | 'artist' | 'station' | 'song' | 'curator' | 'folder'
  name: string
  by: string
  note: string
  image: string | null
  wide: string | null
  color: string
  explicit: boolean
  /** 是否為直播電台（如 Apple Music 1）。 */
  live: boolean
  /** 大卡標籤，例如 "UPDATED PLAYLIST"。 */
  label?: string
  /** 是否為最愛（資料庫清單回報）。 */
  favorite?: boolean
}

export interface AppleMusicTrack {
  id: string
  name: string
  artist: string
  album: string
  albumId: string | null
  artistId: string | null
  image: string | null
  color: string
  /** 長度（秒）。 */
  duration: number
  explicit: boolean
  /** 在專輯中的曲序。 */
  number: number | null
  /** 是否為最愛（登入後針對播放中歌曲回報）。 */
  favorite?: boolean
}

export interface AppleMusicSection {
  title: string
  /** 呈現方式：編輯大圖卡、封面貨架、最近播放或歌曲列。 */
  style: 'hero' | 'shelf' | 'recent' | 'songs'
  items: AppleMusicItem[]
  songs: AppleMusicTrack[]
}

/** 首頁、新發行、電台或分類頁。 */
export interface AppleMusicPage {
  sections: AppleMusicSection[]
}

export interface AppleMusicCollection {
  item: AppleMusicItem
  description: string
  genre: string
  year: number | null
  tracks: AppleMusicTrack[]
}

export interface AppleMusicArtist {
  item: AppleMusicItem
  top: AppleMusicTrack[]
  sections: AppleMusicSection[]
}

export interface AppleMusicResults {
  top: AppleMusicItem[]
  songs: AppleMusicTrack[]
  artists: AppleMusicItem[]
  albums: AppleMusicItem[]
  playlists: AppleMusicItem[]
  stations: AppleMusicItem[]
}

export interface AppleMusicLibrary {
  items: AppleMusicItem[]
  songs: AppleMusicTrack[]
  /** 可選排序方式（名稱以車機語言顯示）與目前排序。 */
  sorts: { id: string; label: string }[]
  sort: string | null
}

/** 向 Apple Music 提出的查詢種類。 */
export type AppleMusicQuestion =
  | { ask: 'home' }
  | { ask: 'new' }
  | { ask: 'radio' }
  | { ask: 'browse' }
  | { ask: 'curator'; id: string }
  | { ask: 'search'; query: string }
  | { ask: 'collection'; id: string }
  | { ask: 'artist'; id: string }
  | { ask: 'library'; shelf: AppleMusicShelf; sort?: string; folder?: string; language?: string }
  | { ask: 'lyrics'; id: string }

export interface AppleMusicAnswers {
  home: AppleMusicPage
  new: AppleMusicPage
  radio: AppleMusicPage
  browse: AppleMusicItem[]
  curator: AppleMusicPage
  search: AppleMusicResults
  collection: AppleMusicCollection
  artist: AppleMusicArtist
  library: AppleMusicLibrary
  lyrics: Lyrics
}

/** Apple Music 目前播放狀態；track 為 null 表示未播放。 */
export interface AppleMusicPlayback {
  track: AppleMusicTrack | null
  context: { id: string; name: string; kind: AppleMusicItem['kind'] } | null
  playing: boolean
  /** 已要求播放但聲音未到（載入／緩衝／尋找中），時間靜止。 */
  loading?: boolean
  position: number
  duration: number
  /** 是否為 90 秒預覽（未登入或無訂閱）。 */
  preview: boolean
  shuffle: boolean
  repeat: AppleMusicRepeat
  /** 頁面播放器音量 0 至 1。 */
  volume: number | null
  next: AppleMusicTrack[]
}

// ---------------------------------------------------------------------------
// 六、YouTube Music
// ---------------------------------------------------------------------------

export type YouTubeMusicRepeat = 'off' | 'all' | 'one'
export type YouTubeMusicRating = 'like' | 'dislike' | 'none'
export type YouTubeMusicShelf = 'playlists' | 'songs' | 'albums' | 'artists' | 'subscriptions' | 'history'
export type YouTubeMusicKind =
  'song' | 'video' | 'episode' | 'album' | 'playlist' | 'artist' | 'channel' | 'podcast' | 'mood'
export type YouTubeMusicStyle = 'shelf' | 'columns' | 'songs' | 'moods' | 'moodRows' | 'about'

/**
 * 頁面要求 YouTube Music 網頁播放器執行的命令，由主機隱藏代行；
 * 登入與 YouTube 共用 Google 帳戶。play 帶 watch 時播放該內容，不帶則繼續。
 */
export type YouTubeMusicCommand =
  | { action: 'start' }
  | { action: 'signIn' }
  | { action: 'signOut' }
  | { action: 'ask'; id: number; question: YouTubeMusicQuestion }
  | { action: 'language'; code: string }
  | { action: 'play'; watch?: YouTubeMusicWatch }
  | { action: 'pause' }
  | { action: 'next' }
  | { action: 'previous' }
  | { action: 'seek'; seconds: number }
  | { action: 'volume'; percent: number }
  | { action: 'shuffle'; on: boolean }
  | { action: 'repeat'; mode: YouTubeMusicRepeat }
  /** 跳至佇列中 index 位置的歌曲（全佇列計）。 */
  | { action: 'jump'; index: number }
  | { action: 'like'; video: string; like: YouTubeMusicRating }
  /** 把歌曲插入佇列：next 為緊接目前歌曲之後，否則加到末尾。 */
  | { action: 'queue'; video: string; next: boolean }
  /** 把專輯／播放清單存入（on）或移出資料庫。 */
  | { action: 'save'; playlist: string; on: boolean }
  /** Song／Video 切換：true 顯示音樂影片畫面。 */
  | { action: 'video'; on: boolean }
  /** 把音樂影片畫面放到畫格的指定矩形（像素，位於頁面之下）。 */
  | { action: 'show'; x: number; y: number; width: number; height: number }
  | { action: 'hide' }

/** 播放目標：歌曲、清單（連同位置）與 YouTube 自帶參數（電台／隨機等）。 */
export interface YouTubeMusicWatch {
  video?: string
  playlist?: string
  params?: string
  index?: number
}

/** YouTube Music 的一個頁面參照：id 連同其參數（心情／榜單等）。 */
export interface YouTubeMusicBrowse {
  id: string
  params?: string
}

/** 卡片或清單列：標題、副標、圖片、目標頁、播放目標與歌曲附加資料。 */
export interface YouTubeMusicItem {
  kind: YouTubeMusicKind
  title: string
  subtitle: string
  image?: string
  browse?: YouTubeMusicBrowse
  play?: YouTubeMusicWatch
  video?: string
  artist?: YouTubeMusicBrowse
  album?: YouTubeMusicBrowse
  duration?: string
  explicit?: boolean
  color?: string
  rank?: string
}

export interface YouTubeMusicSection {
  title: string
  strapline?: string
  style: YouTubeMusicStyle
  items: YouTubeMusicItem[]
  text?: string
  more?: YouTubeMusicBrowse
}

export interface YouTubeMusicChip {
  label: string
  params?: string
  selected?: boolean
}

/** 首頁、探索、一般頁面、歌曲 Related 或資料庫頁。 */
export interface YouTubeMusicPage {
  title?: string
  /** 頁面頂部背景圖（首頁隨心情而變）。 */
  background?: string
  chips: YouTubeMusicChip[]
  sections: YouTubeMusicSection[]
  more?: string
}

export interface YouTubeMusicCollection {
  kind: 'album' | 'playlist'
  title: string
  subtitle: string
  second: string
  by: string
  byPage?: YouTubeMusicBrowse
  image?: string
  description: string
  play?: YouTubeMusicWatch
  shuffle?: YouTubeMusicWatch
  radio?: YouTubeMusicWatch
  playlist?: string
  saved?: boolean
  tracks: YouTubeMusicItem[]
  sections: YouTubeMusicSection[]
  more?: string
}

export interface YouTubeMusicArtist {
  name: string
  description: string
  image?: string
  subscribers: string
  shuffle?: YouTubeMusicWatch
  radio?: YouTubeMusicWatch
  sections: YouTubeMusicSection[]
}

export interface YouTubeMusicResults {
  top?: YouTubeMusicItem
  topSongs: YouTubeMusicItem[]
  chips: YouTubeMusicChip[]
  items: YouTubeMusicItem[]
  more?: string
}

export interface YouTubeMusicSuggestions {
  texts: string[]
  items: YouTubeMusicItem[]
}

export interface YouTubeMusicLyrics {
  text: string
  source: string
}

/** 向 YouTube Music 提出的查詢種類。 */
export type YouTubeMusicQuestion =
  | { ask: 'home'; chip?: string; more?: string }
  | { ask: 'explore' }
  | { ask: 'browse'; page: YouTubeMusicBrowse }
  | { ask: 'search'; query: string; filter?: string; more?: string }
  | { ask: 'suggest'; query: string }
  | { ask: 'collection'; id: string; more?: string }
  | { ask: 'artist'; id: string }
  | { ask: 'library'; shelf: YouTubeMusicShelf }
  | { ask: 'lyrics'; video: string }
  | { ask: 'related'; video: string }

export interface YouTubeMusicAnswers {
  home: YouTubeMusicPage
  explore: YouTubeMusicPage
  browse: YouTubeMusicPage
  search: YouTubeMusicResults
  suggest: YouTubeMusicSuggestions
  collection: YouTubeMusicCollection
  artist: YouTubeMusicArtist
  library: YouTubeMusicPage
  lyrics: YouTubeMusicLyrics
  related: YouTubeMusicPage
}

/** 播放中的歌曲資料。 */
export interface YouTubeMusicTrack {
  video: string
  title: string
  artists: string
  artist?: YouTubeMusicBrowse
  album: string
  albumPage?: YouTubeMusicBrowse
  image?: string
  duration: number
  kind: YouTubeMusicKind
  like: YouTubeMusicRating
  hasVideo: boolean
}

/** YouTube Music 目前播放狀態，含佇列位置與廣告標記。 */
export interface YouTubeMusicPlayback {
  track: YouTubeMusicTrack
  playing: boolean
  loading: boolean
  position: number
  duration: number
  shuffle: boolean
  repeat: YouTubeMusicRepeat
  volume: number | null
  video: boolean
  /** 佇列片段；start 為其在全佇列的起點，index 為目前歌曲位置。 */
  queue: YouTubeMusicItem[]
  start: number
  index: number
  from: string
  ad: boolean
}

// ---------------------------------------------------------------------------
// 七、YouTube
// ---------------------------------------------------------------------------

/** 頁面要求 YouTube 播放器（隱藏於頁面之下）或 YouTube 本身執行的命令。 */
export type YouTubeCommand =
  | { action: 'load'; video: string; start?: number }
  | { action: 'play' }
  | { action: 'pause' }
  | { action: 'seek'; seconds: number }
  | { action: 'volume'; percent: number }
  | { action: 'captions'; track: string | null }
  | { action: 'quality'; quality: string }
  | { action: 'rate'; rate: number }
  | { action: 'audioTrack'; id: string }
  | { action: 'stableVolume'; on: boolean }
  | { action: 'voiceBoost'; on: boolean }
  /** 把影片畫面放到畫格指定位置（像素）。 */
  | { action: 'show'; x: number; y: number; width: number; height: number; crop?: boolean }
  | { action: 'hide' }
  | { action: 'close' }
  | { action: 'language'; code: string }
  | { action: 'search'; id: number; query: string; more?: string; filter?: 'channels' | 'playlists' }
  | { action: 'playlist'; id: number; playlist: string; more?: string }
  | { action: 'channel'; id: number; channel: string; more?: string }
  | { action: 'subscribe'; id: number; channel: string; on: boolean }
  | { action: 'suggest'; id: number; query: string }
  | { action: 'related'; id: number; video: string }
  | { action: 'feed'; id: number; which: 'home' | 'subscriptions'; more?: string }
  | { action: 'signIn' }
  | { action: 'signOut' }

/**
 * YouTube 播放器狀態。state 沿用播放器編碼：
 * -1 未開始、0 已結束、1 播放中、2 已暫停、3 緩衝中、5 已排入。
 */
export interface YouTubeState {
  video: string | null
  title: string
  author: string
  live: boolean
  state: number
  /** 目前時刻（秒）。 */
  time: number
  duration: number
  volume: number
  ad: boolean
  /** 可用字幕軌（YouTube 的 id，如 .en、a.en 為自動字幕）與目前顯示者（null 為無）。 */
  captions: { track: string; name: string }[]
  caption: string | null
  /** 可用畫質（最佳在前）與所選／實際播放畫質；auto 為 YouTube 自行選擇。 */
  qualities: { quality: string; label: string }[]
  quality: string
  qualityLabel: string
  /** 可選速度、目前速度、音軌與目前音軌；Stable volume／Voice boost 為 null 表示影片不提供。 */
  rates: number[]
  rate: number
  audioTracks: { id: string; name: string; original: boolean }[]
  audioTrack: string | null
  stableVolume: boolean | null
  voiceBoost: boolean | null
}

/** 清單中的一條影片；文字皆為 YouTube 原文（車機語言）。 */
export interface YouTubeVideo {
  video: string
  title: string
  channel: string
  avatar: string | null
  thumbnail: string | null
  /** 長度文字如 "13:34"；直播為空。 */
  duration: string
  /** 觀看數文字如 "17K"。 */
  views: string
  /** 發佈時間文字如 "2 days ago"。 */
  age: string
  live: boolean
  /** 頻道 id（未知時缺漏）。 */
  channelId?: string
}

/** 一個頻道；文字皆為 YouTube 原文。 */
export interface YouTubeChannel {
  channel: string
  name: string
  avatar: string | null
  banner: string | null
  handle: string
  subscribers: string
  videos: string
  /** 是否已訂閱；null 表示未登入或未知。 */
  subscribed?: boolean | null
}

/** 一個播放清單；after 為搜尋結果中排在其前的影片數。 */
export interface YouTubePlaylist {
  playlist: string
  title: string
  channel: string
  channelId?: string
  thumbnail: string | null
  count: string
  views: string
  after: number
}

/** YouTube 查詢的答案；failed 表示未獲回覆。 */
export interface YouTubeAnswer {
  videos?: YouTubeVideo[]
  more?: string | null
  suggestions?: string[]
  channels?: YouTubeChannel[]
  channel?: YouTubeChannel | null
  playlists?: YouTubePlaylist[]
  playlist?: YouTubePlaylist | null
  failed?: boolean
}

// ---------------------------------------------------------------------------
// 八、鍵盤輸入與路線規劃
// ---------------------------------------------------------------------------

/** 輸入的一個單位：一段文字，或有特殊意義的按鍵。 */
export type TypedEvent =
  | { text: string }
  | { key: 'backspace' | 'wordBackspace' | 'enter' | 'escape' }
  | { ime: { compose: string; candidates: string[] } }

/**
 * 玩家實體鍵盤是否正輸入至所選欄位：
 * off 為未選欄位、typing 為輸入中、paused 為按鍵歸遊戲（車輛移動等情況）。
 */
export type TypingState = 'off' | 'typing' | 'paused'

/** 對遊戲路線的要求：加中途站、移除一個中途站、單獨前往某地，或清除中途站。 */
export type RouteAction = 'addStop' | 'removeStop' | 'go' | 'end'

/**
 * 主機自行規劃的一條路線：規劃取向、長度（米）與時間（秒，均以地圖地面計，
 * 頁面再換算為遊戲比例），以及沿地圖節點的折線（[x, z]，米）。
 */
export interface PlannedRoute {
  plan: 'fastest' | 'shortest' | 'smallRoads' | 'other'
  length: number
  seconds: number
  line: [number, number][]
}

/**
 * 遊戲對路線要求的回覆：done 為完成，其餘為未能完成的原因
 * （noAnswer 為無遊戲可問或逾時；elevated 為遊戲以管理員身分運行而無法讀取其路線）。
 */
export type RouteAnswer =
  'done' | 'alreadyThere' | 'onJob' | 'full' | 'noSuchNode' | 'unsupported' | 'unexpected' | 'noAnswer' | 'elevated'

// ---------------------------------------------------------------------------
// 九、主機送往頁面的訊息
// ---------------------------------------------------------------------------

/** 主機送往駕駛室頁面的全部訊息，以 type 區分。 */
export type HostMessage =
  | { type: 'telemetry'; data: Telemetry }
  | { type: 'truck'; data: TruckInfo }
  | { type: 'job'; data: JobInfo }
  /** 遊戲正繪製的畫面佈局 id；未繪製任何畫面時為 null，到達時會核對已知 id。 */
  | { type: 'screen'; layout: string | null }
  /** 頁面需套用的設定；載入時及每次變更時送出。 */
  | {
      type: 'settings'
      truckStrip: string
      wallpaper?: string | null
      iconSet?: string | null
      iconStyle?: string
      /** 地圖建築是否立體升起。 */
      buildings?: boolean
      /** 地圖道路是否升至真實高度。 */
      roads?: boolean
      equalizer?: Equalizer
      equalizerCustom?: boolean
      /** 伴隨程式選定的語言（遊戲代碼如 de_de）；null 為跟隨遊戲。 */
      language?: string | null
      /** 首頁顯示哪些重疊的音樂／影片應用。 */
      apps?: Partial<Record<'music' | 'spotify' | 'youtube' | 'youtubeMusic', boolean>>
    }
  /** 玩家自訂桌布與圖示集清單。 */
  | { type: 'customize'; wallpapers: CustomWallpaper[]; iconSets: IconSet[] }
  /** 播放中的頻譜柱（低頻至高頻、八度間隔，每柱 0 至 255；停止時全 0），僅在頁面要求期間送出。 */
  | { type: 'spectrum'; bars: number[] }
  /** 游標由主機繪製（true）或由頁面自繪。 */
  | { type: 'cursor'; host: boolean }
  /** 玩家擁有車庫的城市與總部城市，來自最近存檔。 */
  | { type: 'garages'; owned: string[]; headquarters: string | null }
  /** 對頁面 route 要求（id）的遊戲回覆。 */
  | { type: 'routeAnswer'; id: number; answer: RouteAnswer }
  /** 對頁面 routes 要求（id）的主機自規劃路線；空清單表示無路網或無路可達。 */
  | { type: 'routes'; id: number; routes: PlannedRoute[] }
  /**
   * routes 要求中第 index 條路線的繪製依據，逐條讀取後送出：
   * 地圖節點 [x, z, 前向 x, 前向 z]、路口走法與偏右距離。
   */
  | {
      type: 'offeredWays'
      id: number
      index: number
      nodes: [number, number, number, number][]
      paths: [number, [number, number][]][]
      shifts: [number, number][]
    }
  /** 遊戲 GPS 是否跟隨所選路線；answer 為 "ownWay" 表示遊戲堅持另走他路。 */
  | { type: 'followed'; id: number; follows: boolean; answer: string }
  /** detours 要求中各停靠點增加的行程秒數（依提問次序；null 為未知）。 */
  | { type: 'detours'; id: number; seconds: (number | null)[] }
  /** 玩家在實體鍵盤輸入的內容（舊至新；貼上以整段文字到達）。 */
  | { type: 'typed'; events: TypedEvent[] }
  | { type: 'typingState'; state: TypingState }
  /** 是否在不支援的地圖上遊玩，以及遊戲語言。 */
  | { type: 'mapBlock'; hvt: boolean; language: string | null }
  /** 玩家檔案是否開啟遊戲時區（時鐘顯示貨車所在地時間）。 */
  | { type: 'timeZones'; on: boolean }
  /** 玩家檔案的單位設定：true 為英里／mph，false 為公里／km/h，null 為未有說明。 */
  | { type: 'units'; mph: boolean | null }
  /**
   * 遊戲 GPS 路線的節點序列 [x, z, 前向 x, 前向 z, 剩餘距離, 高度]（米）；
   * 無路線時 nodes 為 null。
   */
  | { type: 'route'; id: number | null; nodes: [number, number, number, number, number, number][] | null }
  /**
   * 路線各路口的走法、轉向（種類、角度、圓環出口）與偏右距離，均以
   * 節點索引標記。lanes 是行車線高亮的可用車道集合
   * [span, 轉向 span, 證據, [[起偏差, 訖偏差, 首選, 專用], …]]，
   * 未證明的路段不給；舊主機不送此欄位。
   */
  | {
      type: 'routePaths'
      id: number
      paths: [number, [number, number][]][]
      maneuvers: [number, string, number, number | null][]
      shifts: [number, number][]
      lanes?: [number, number, string, [number, number, boolean, boolean][]][]
    }
  /** 貨車在路線上的進度：前方節點的索引。 */
  | { type: 'routeNext'; next: number }
  /** 在貨車畫面上開啟／關閉車機（伴隨程式的開關）。 */
  | { type: 'yestplay'; open: boolean }
  /** YouTube 播放器狀態；null 表示未運行。 */
  | { type: 'youtube'; state: YouTubeState | null }
  /** 對帶 id 的 youtube 查詢的回覆。 */
  | ({ type: 'youtubeAnswer'; id: number } & YouTubeAnswer)
  /** 遊戲視窗是否可見（false 為最小化或在其他桌面）。 */
  | { type: 'gameShown'; shown: boolean }
  /** 玩家在路線 id 上自設的中途站節點索引（升序，不含目的地）。 */
  | { type: 'routeStops'; id: number | null; stops: number[] }
  /** 遊戲選單已消失但仍暫停：貨車移動前的靜止畫面。 */
  | { type: 'menuGone'; gone: boolean }
  /** 玩家自訂按鍵在遊戲中被按下。 */
  | { type: 'keybind'; action: KeybindAction }
  /** 遊戲是否運行中；關閉時頁面斷電並忘記最後遙測。 */
  | { type: 'game'; running: boolean }
  /** 是否在 TruckersMP 下運行，及是哪款遊戲（缺漏／null 為未說明）。 */
  | { type: 'truckersmp'; on: boolean; game?: 'ets2' | 'ats' | null }
  /** TruckersMP 下附近玩家：伺服器 id、自身編號，及他人編號與世界座標／航向。 */
  | { type: 'nearby'; server: number | null; local: number | null; players: [number, number, number, number][] }
  /** YouTube 是否已登入及帳戶頭像（不含其他帳戶資料）。 */
  | { type: 'youtubeAccount'; signedIn: boolean; avatar: string | null }
  /** Google 登入視窗是否在桌面開啟。 */
  | { type: 'youtubeSignIn'; open: boolean }
  /** 車機顯示的地圖資料夾與建置時刻；null 表示尚無地圖。 */
  | { type: 'map'; folder: string | null; built: number | null }
  /** Spotify 網頁播放器狀態（null 為未運行）與登入視窗是否開啟。 */
  | { type: 'spotify'; signedIn: boolean | null; playing: boolean | null; signingIn: boolean }
  /** 對 Spotify 查詢 id 的回覆；failed 表示未獲回覆。 */
  | ({ type: 'spotifyAnswer'; id: number; failed?: boolean } & Partial<SpotifyAnswers>)
  /** Spotify 播放狀態；null 表示未播放。 */
  | { type: 'spotifyPlayback'; playback: SpotifyPlayback | null }
  /** Apple Music 網頁播放器狀態（null 為未運行）、登入視窗與帳戶頭像。 */
  | {
      type: 'appleMusic'
      signedIn: boolean | null
      playing: boolean | null
      signingIn: boolean
      avatar: string | null
    }
  /** 對 Apple Music 查詢 id 的回覆；failed 表示未獲回覆。 */
  | ({ type: 'appleMusicAnswer'; id: number; failed?: boolean } & Partial<AppleMusicAnswers>)
  /** Apple Music 播放狀態；null 表示未播放。 */
  | { type: 'appleMusicPlayback'; playback: AppleMusicPlayback | null }
  /** YouTube Music 網頁播放器狀態（null 為未運行）、登入視窗與帳戶頭像。 */
  | {
      type: 'youtubeMusic'
      signedIn: boolean | null
      playing: boolean | null
      signingIn: boolean
      avatar: string | null
    }
  /** 對 YouTube Music 查詢 id 的回覆；failed 表示未獲回覆。 */
  | ({ type: 'youtubeMusicAnswer'; id: number; failed?: boolean } & Partial<YouTubeMusicAnswers>)
  /** YouTube Music 播放狀態；null 表示未播放。 */
  | { type: 'youtubeMusicPlayback'; playback: YouTubeMusicPlayback | null }

// ---------------------------------------------------------------------------
// 十、頁面送往主機的訊息
// ---------------------------------------------------------------------------

/** 駕駛室頁面送往主機的全部訊息，以 type 區分。 */
export type PageMessage =
  | { type: 'ready' }
  /** 啟動階段進度，供主機啟動日誌記錄。 */
  | { type: 'startup'; stage: string }
  /** 車機導航提示摘要，有路線時每 30 秒送出一次供主機日誌記錄。 */
  | { type: 'guidance'; line: string }
  /** 車機是否在貨車畫面上開啟；連接時及每次變更時送出，供伴隨程式顯示。 */
  | { type: 'yestplay'; open: boolean }
  /** 設定中選定的桌布，存入主機設定。 */
  | { type: 'wallpaper'; id: string }
  /** 是否保留貨車自身資訊條，存入主機設定。 */
  | { type: 'truckStrip'; strip: 'auto' | 'off' }
  /** 等化器曲線與是否啟用自訂曲線，存入設定並供所有播放器使用。 */
  | ({ type: 'equalizer'; custom: boolean } & Equalizer)
  /** 是否需要頻譜資料（等化器設定頁開啟期間）。 */
  | { type: 'spectrum'; on: boolean }
  /** 畫面亮度滑桿位置（0 至 1），主機據此縮放整幀光度。 */
  | { type: 'brightness'; level: number }
  /** 游標之下是否為淺色，主機據此把游標繪成深色。 */
  | { type: 'cursorLight'; light: boolean }
  /** 主機游標可見範圍（頁面像素，含圓角半徑）。 */
  | { type: 'cursorArea'; area: { left: number; top: number; right: number; bottom: number; radius: number } }
  /** 變更遊戲 GPS 路線（地圖搜尋），主機以 routeAnswer 連同同一 id 回覆。 */
  | { type: 'route'; id: number; action: RouteAction; node?: string }
  /** 查詢前往某地圖節點的候選路線（出發前供選擇）。 */
  | { type: 'routes'; id: number; node: string; also?: string }
  /** 沿 routes 要求 id 的第 index 條候選路線出發，主機以 followed 回覆。 */
  | { type: 'follow'; id: number; index: number }
  /** 查詢停靠各節點會為現行路線增加多少行程。 */
  | { type: 'detours'; id: number; nodes: string[] }
  /** 目前選定的文字欄位編號（每次選取遞增，0 為無），供實體鍵盤輸入。 */
  | { type: 'typing'; selection: number }
  /** 頁面鍵盤語言：英文時字母直接上欄位，不走拼音掛鈎。 */
  | { type: 'typingEnglish'; english: boolean }
  | { type: 'youtube'; command: YouTubeCommand }
  | { type: 'spotify'; command: SpotifyCommand }
  | { type: 'appleMusic'; command: AppleMusicCommand }
  | { type: 'youtubeMusic'; command: YouTubeMusicCommand }

// ---------------------------------------------------------------------------
// 十一、WebView2 橋接層
// ---------------------------------------------------------------------------

/** 主機注入頁面的訊息通道；僅在 WebView2 環境存在。 */
interface HostBridgeChannel {
  addEventListener(type: 'message', listener: (event: { data: HostMessage }) => void): void
  removeEventListener(type: 'message', listener: (event: { data: HostMessage }) => void): void
  postMessage(message: PageMessage): void
}

declare global {
  interface Window {
    chrome?: { webview?: HostBridgeChannel }
  }
}

/** 取得主機通道；普通瀏覽器預覽時為 undefined。 */
function currentBridge(): HostBridgeChannel | undefined {
  return window.chrome?.webview
}

/**
 * 是否為伴隨程式引導中的即時示範頁（網址帶 demo 參數）：
 * 即使在 WebView2 內也不是主機頁面。
 */
export const IS_DEMO = typeof location !== 'undefined' && new URLSearchParams(location.search).has('demo')

/** 頁面是否在主機內運行（非普通瀏覽器預覽，亦非示範頁）。 */
export function isInHost(): boolean {
  return !IS_DEMO && currentBridge() !== undefined
}

/**
 * 訂閱主機訊息，回傳取消訂閱函數。
 *
 * 訂閱同時通知主機頁面已就緒，令其重送目前狀態：
 * 頁面（重新）載入前送出的狀態已遺失，而部分狀態只在變更時才送出。
 * 單一訊息處理出錯不會中斷其餘訊息的派發，同一類錯誤只記錄一次。
 */
export function subscribeHostMessages(listener: (message: HostMessage) => void): () => void {
  const bridge = currentBridge()
  if (!bridge) return () => {}
  const alreadyReported = new Set<string>()
  const dispatch = (event: { data: HostMessage }) => {
    try {
      const incoming = event.data
      if (!incoming || typeof incoming.type !== 'string') return
      listener(incoming)
    } catch (error) {
      const kind = event.data?.type ?? 'unknown'
      if (!alreadyReported.has(kind)) {
        alreadyReported.add(kind)
        console.error(`host message ${kind} failed`, error)
      }
    }
  }
  bridge.addEventListener('message', dispatch)
  bridge.postMessage({ type: 'ready' })
  return () => bridge.removeEventListener('message', dispatch)
}

/** 向主機送出訊息；普通瀏覽器預覽時不作任何事。 */
export function postToHost(message: PageMessage): void {
  currentBridge()?.postMessage(message)
}
