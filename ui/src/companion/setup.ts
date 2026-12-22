import { call } from './bridge'
import type { HostStatus } from './useHostStatus'

/**
 * 安裝與設定流程的資料形狀及主程式指令。
 * 型別鏡像主程式 setup 模組的回傳結構，欄位名稱與值域不可自行更改；
 * 本檔只負責轉發指令，不含任何開啟或安裝邏輯本身。
 */

// ── 遊戲種類 ──────────────────────────────────────────────────────

/** SCS 的兩款貨車遊戲，鏡像主程式 game::Kind。 */
export type GameKind = 'ets2' | 'ats'

/** 兩款遊戲的正式名稱：屬專有名詞，各語言相同，不放進句子中使用。 */
export const GAME_NAMES: Record<GameKind, string> = {
  ets2: 'Euro Truck Simulator 2',
  ats: 'American Truck Simulator',
}

/** 玩家慣用的簡稱，用於設定清單的遊戲名稱下方。 */
export const GAME_SHORT_NAMES: Record<GameKind, string> = { ets2: 'ETS2', ats: 'ATS' }

/** 本程式支援的遊戲，順序即 companion 列出時的次序。 */
export const GAME_KINDS: GameKind[] = ['ets2', 'ats']

// ── 遊戲安裝資料 ──────────────────────────────────────────────────

/** 電腦上的一份遊戲安裝，鏡像主程式 setup::GameInfo。 */
export interface GameInfo {
  kind: GameKind
  dir: string
  foundBy: 'steam' | 'installed' | 'chosen'
  version: string | null
  /** 本程式是否已在這個遊戲版本上試行過。 */
  tested: boolean
  dlcs: number
}

/** 整體設定狀態，鏡像主程式 setup::SetupState。 */
export interface SetupState {
  /** 新手引導是否已完成；完成後 companion 直接開啟自身頁面。 */
  finished: boolean
  /** 目前已設定好的遊戲（優先 ETS2，否則取已設定的一款）；未設定時為 null。 */
  game: GameInfo | null
  /** 所有已設定好的遊戲。 */
  games: GameInfo[]
  /** 程式更新後，遊戲內的插件與模組需要換新；待遊戲關閉後補裝。 */
  updated: boolean
  /** 需要補裝新插件與模組的遊戲。 */
  outdated: GameInfo[]
  /** 在電腦上找到的全部遊戲安裝。 */
  found: GameInfo[]
  gameRunning: boolean
  /**
   * 引導流程使用的語言代碼（如 `tr_tr`）：取自遊戲本身，
   * 或試用時以 YESTPLAY_LANGUAGE 指定；遊戲從未啟動過時為 null，
   * 此時改用 Windows 的語言。
   */
  language: string | null
}

// ── 遊戲檢查結果 ──────────────────────────────────────────────────

/** 一輛受支援貨車在遊戲內的可用情況。 */
export interface TruckCheck {
  /** 識別碼（如 `scania-smart-dash`）；含詞語的名稱會譯成玩家語言顯示。 */
  id: string
  /** 英文名稱。 */
  name: string
  /** `notYet` 表示遊戲內已有此車，但螢幕尚未支援繪製。 */
  fit: 'ready' | 'notInGame' | 'notYet'
  /** 是否來自模組而非遊戲本體。 */
  fromMod: boolean
}

/** 一個玩家檔案的地圖檢查結果。 */
export interface ProfileCheck {
  name: string
  /** 檔案所在資料夾；主機地圖狀態以此識別（ProfileMap.dir）。 */
  dir: string
  /** 地圖名稱，如 `europe`，或獨立地圖模組的名稱。 */
  map: string
  /** 會改變此地圖的模組，名稱取自遊戲本身的標示。 */
  mapMods: string[]
  /** 無法讀取的地圖模組數量。 */
  unreadable: number
  /** 是否使用不獲允許的 HVT 地圖。 */
  hvtMap: boolean
}

/** 檢查一份遊戲安裝所得的結果，鏡像主程式 setup::GameCheck。 */
export interface GameCheck {
  game: GameInfo
  /** DLC 總數（每個 Steam DLC 計一項，塗裝與旗幟包亦計算在內）。 */
  dlcs: number
  /** 會改變地圖的 DLC 名稱。 */
  mapDlcs: string[]
  /** 玩家檔案清單，最近儲存的排最前。 */
  profiles: ProfileCheck[]
  /** 受支援的貨車，以及玩家在每輛車上是否可用。 */
  trucks: TruckCheck[]
  /** 無法以此遊戲建立模組的原因；可以建立時為 null。 */
  modProblem: string | null
  plugin: 'missing' | 'current' | 'different'
  /** 遊戲內其他佔用貨車螢幕的 CarPlay 類程式，需要移除。 */
  otherApps: 'ymnOne'[]
}

// ── 安裝與解除安裝結果 ────────────────────────────────────────────

/** 插件處理的結果，鏡像主程式 setup::PluginOutcome。 */
export type PluginOutcome =
  | { state: 'installed' }
  | { state: 'inUse' }
  | { state: 'needsAdministrator' }
  | { state: 'declined' }
  | { state: 'failed'; error: string }

/** 裝入遊戲的回報，鏡像主程式 setup::InstallReport。 */
export interface InstallReport {
  plugin: PluginOutcome
  modError: string | null
  /** 已成功設定於此遊戲；下一步是建立其地圖。 */
  done: boolean
}

/**
 * 從遊戲移除的回報，鏡像主程式 setup::UninstallReport。
 * 其中的 plugin 為 `installed` 時，代表插件已成功移除
 * （沿用安裝結果的狀態值，方向相反）。
 */
export interface UninstallReport {
  plugin: PluginOutcome
  modError: string | null
  profilesChanged: number
  profilesFailed: number
  /** 已完全離開遊戲；下一步可離開電腦。 */
  done: boolean
}

// ── 設定流程指令 ──────────────────────────────────────────────────

export const setupState = () => call<SetupState>('setup_state')
export const gameRunning = () => call<boolean>('game_running')

/**
 * 重新準備地圖：給出資料夾（ProfileMap.folder）時只重做那些地圖，
 * 未給出時重做全部，包括先前失敗的；期間駕駛室繼續使用現有地圖。
 */
export const prepareMapsAgain = (folders?: string[]) =>
  call<void>('prepare_maps_again', { folders: folders ?? null })

/**
 * 開啟 Windows 資料夾選擇器：回傳所選位置的遊戲，
 * 玩家取消時為 null；所選資料夾並非遊戲時以錯誤拒絕。
 */
export const chooseGameFolder = (title: string) => call<GameInfo | null>('choose_game_folder', { title })

export const checkGame = (dir: string) => call<GameCheck>('check_game', { dir })

export const installIntoGame = (dir: string, administrator: boolean) =>
  call<InstallReport>('install_into_game', { dir, administrator })

export const finishSetup = () => call<void>('finish_setup')

// ── 地圖位址 ──────────────────────────────────────────────────────

/** companion 提供玩家地圖的本機來源（主程式 main.rs 的 yestplay-maps）。 */
const MAP_ORIGIN = 'http://yestplay-maps.localhost'

/** 由主機狀態組出目前地圖的位址與建立時間；未有地圖資料夾時為 null。 */
export function defaultMapAddress(status: HostStatus | null): { base: string; built: number | null } | null {
  if (!status?.mapFolder) return null
  return { base: `${MAP_ORIGIN}/${encodeURIComponent(status.mapFolder)}`, built: status.mapBuilt }
}

// ── 解除安裝指令 ──────────────────────────────────────────────────

/** 在遊戲關閉時，把本程式從遊戲中移除（檔案模組、螢幕設定與插件）。 */
export const uninstallFromGame = (administrator: boolean) =>
  call<UninstallReport>('uninstall_from_game', { administrator })

/**
 * 在解除安裝畫面顯示進度期間清除程式資料（可能需時）：
 * 先停止引擎，再清除登入資料；除非 keep 為真，
 * 地圖、玩家自訂外觀與設定亦一併清除。
 */
export const removeData = (keep: boolean) => call<void>('remove_data', { keep })

/**
 * 離開電腦並結束程式：移除使用中的檔案與已安裝的程式本體；
 * keep 為真時保留設定與地圖。
 */
export const leavePc = (keep: boolean) => call<void>('leave_pc', { keep })
