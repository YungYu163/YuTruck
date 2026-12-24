import { create } from 'zustand'
import { createJSONStorage, persist } from 'zustand/middleware'
import {
  type Equalizer,
  FLAT,
  type HostMessage,
  hasTruck,
  type JobInfo,
  IS_DEMO,
  type KeybindAction,
  isInHost,
  postToHost,
  subscribeHostMessages,
  type Telemetry,
  toEqualizer,
  type TruckInfo,
} from '../../shared/host'
import type { Maneuver, TurnKind } from '../maps/guidance'
import {
  receiveAnswer as receiveAppleMusicAnswer,
  receivePlayback as receiveAppleMusicPlayback,
  useAppleMusic,
} from '../apps/music/appleMusic'
import {
  receiveAnswer as receiveSpotifyAnswer,
  receivePlayback,
  receiveState as receiveSpotifyState,
} from '../apps/spotify/spotify'
import { receiveAnswer, receiveState, useYouTube } from '../apps/youtube/youtube'
import {
  receiveAnswer as receiveYouTubeMusicAnswer,
  receivePlayback as receiveYouTubeMusicPlayback,
  receiveState as receiveYouTubeMusicState,
} from '../apps/youtubeMusic/youtubeMusic'
import { useKeyboard } from '../keyboard/store'
import { receiveMapFolder } from '../maps/mapData'
import { receiveDetours, receiveFollowed, receiveRouteAnswer, receiveRoutes } from '../maps/routeChange'
import { type LaneGuide, laneGuidesOf, laneStackFault } from '../maps/laneGuide'
import { type Point, restLine, type RouteNode, routeSpans } from '../maps/route'
import { DEFAULT_WALLPAPER_ID } from '../wallpapers'
import { isReleasedApp } from './apps'
import { ALL_APPS_SHOWN, type AppShow, toAppShow } from '../../shared/appShow'
import type { AppearanceMode } from './appearance'
import { afterRunningTransition, animateNavigation, launchFor, type LaunchOrigin } from './launch'
import {
  INITIAL_NAVIGATION,
  navigate,
  type NavigationAction,
  type NavigationState,
  type Route,
  routeKey,
} from './navigation'
import { isIconStyle, setIcons, useLooks } from './looks'
import type { OemMode } from './oem'
import { INITIAL_POWER, power, type PowerEvent, type PowerState } from './power'
import { isScreenLayoutId, type ScreenLayoutId } from './screen'
import { DEFAULT_TEXT_SIZE, STEPS_ADDED_BELOW, toTextSize } from './textSize'

// 駕駛室的兩個 store：
// - useCabin：介面按它繪製的狀態與玩家選擇，一部分會持久保存；
// - useLive：遊戲即時資料，遙測每秒更新多達二十次，元件只訂閱自己
//   需要的欄位。
// 另加主機訊息的入口（connectHost）與帶動畫判定的導航（go）。

/** 儀表板上可關閉的小工具（有路線時逐向指示恆常顯示，不在此列）。 */
export type DashboardWidget = 'nowPlaying' | 'destination'

export const DASHBOARD_WIDGETS: readonly DashboardWidget[] = ['nowPlaying', 'destination']

interface CabinState {
  navigation: NavigationState
  appearanceMode: AppearanceMode
  wallpaperId: string
  /** 儀表板顯示哪些小工具（設定 › 儀表板）。 */
  dashboardWidgets: Record<DashboardWidget, boolean>
  /** 正在播放與音樂裏的專輯封面（設定 › 正在播放）；關閉就只顯示音符。 */
  albumArt: boolean
  /** 行車時地圖在儀表板裏放大佔滿、畫面其餘不動（設定 › 儀表板）；關閉就恆常顯示小工具。 */
  mapGrows: boolean
  /** 時鐘用 24 小時制（設定 › 日期與時間）；關閉就 12 小時制帶上午／下午。 */
  hours24: boolean
  /** 應用文字大小，`TEXT_SIZES` 的一級（設定 › 外觀 › 文字大小）。 */
  textSize: number
  /** 所有玻璃表面變平、實心，不透出背後（設定 › 外觀，如手機的輔助功能選項）。 */
  reduceTransparency: boolean
  /** 貨車原廠邊條保留（`auto`）與否，在伴隨視窗設定，由主機送來。 */
  oemMode: OemMode
  /** 地圖的建築物是否立體升起，在伴隨視窗設定，由主機送來。 */
  mapBuildings: boolean
  /** 地圖的道路是否升到真實高度，同樣在那裏設定。 */
  mapRoads: boolean
  /**
   * 玩家自己的音調曲線（設定 › 等化器），以及它是否生效（自訂）還是
   * 用喇叭原調（建議、平直）：跟車機設定一起保存，由主機送來。
   */
  equalizer: Equalizer
  equalizerCustom: boolean
  /**
   * 畫面亮度（設定 › 外觀）：滑桿位置，0 至 1，1 最光。主機按它縮放
   * 畫面所有光線——真亮度，不是蓋一層黑。
   */
  brightness: number
  power: PowerState
  /**
   * 畫面已交回貨車（顯示原廠畫面，留一顆車機按鈕回來），如 CarPlay 的
   * 車輛鍵。不保存：每次開電車機都回來，如 CarPlay 重新連接。平板上
   * 永不開啟——那不是貨車的畫面，交回去甚麼都不會顯示。
   */
  truckScreen: boolean
  navigate(action: NavigationAction): void
  setAppearanceMode(mode: AppearanceMode): void
  setWallpaper(id: string): void
  setDashboardWidget(widget: DashboardWidget, shown: boolean): void
  setAlbumArt(shown: boolean): void
  setMapGrows(on: boolean): void
  setHours24(on: boolean): void
  setTextSize(step: number): void
  setReduceTransparency(on: boolean): void
  /** 設定曲線的其中一頻段（設定 › 等化器，同時選了自訂）：所有播放器都按它播，並跟車機設定保存。 */
  setEqualizerBand(band: keyof Equalizer, db: number): void
  /** 自訂（曲線生效）或建議（平直）；曲線本身兩者都保留。 */
  chooseEqualizer(custom: boolean): void
  /** 曲線回復平直。 */
  resetEqualizer(): void
  setBrightness(level: number): void
  setOemMode(mode: OemMode): void
  /** 玩家在設定裏的選擇：即時套用，並跟車機設定保存。 */
  chooseOemMode(mode: OemMode): void
  powerEvent(event: PowerEvent): void
  setTruckScreen(shown: boolean): void
}

/** 重啟後保留下來的：你在哪裏、你的選擇；電源狀態永不保留。 */
type Persisted = Pick<
  CabinState,
  | 'navigation'
  | 'appearanceMode'
  | 'wallpaperId'
  | 'dashboardWidgets'
  | 'albumArt'
  | 'mapGrows'
  | 'hours24'
  | 'textSize'
  | 'reduceTransparency'
  | 'brightness'
>

const ALL_WIDGETS: Record<DashboardWidget, boolean> = { nowPlaying: true, destination: true }

/** 把數值夾在 0 至 1 之間。 */
function clamp01(value: number): number {
  return Math.max(0, Math.min(1, value))
}

/** 在主機裏才把訊息送給主機；純瀏覽器預覽沒有主機可送。 */
function postIfHost(message: Parameters<typeof postToHost>[0]): void {
  if (isInHost()) postToHost(message)
}

/** 把等化器現況告訴主機，跟車機設定一起保存。 */
function postEqualizer(custom: boolean, equalizer: Equalizer): void {
  postIfHost({ type: 'equalizer', custom, ...equalizer })
}

export const useCabin = create<CabinState>()(
  persist(
    (set) => ({
      navigation: INITIAL_NAVIGATION,
      appearanceMode: 'auto',
      wallpaperId: DEFAULT_WALLPAPER_ID,
      dashboardWidgets: ALL_WIDGETS,
      albumArt: true,
      mapGrows: true,
      hours24: true,
      textSize: DEFAULT_TEXT_SIZE,
      reduceTransparency: false,
      oemMode: 'auto',
      mapBuildings: true,
      mapRoads: true,
      equalizer: FLAT,
      equalizerCustom: false,
      brightness: 1,
      power: INITIAL_POWER,
      navigate: (action) => set((state) => ({ navigation: navigate(state.navigation, action) })),
      setAppearanceMode: (appearanceMode) => set({ appearanceMode }),
      setWallpaper: (id) => {
        set({ wallpaperId: id })
        // 跟車機設定一起保存，伴隨視窗的自訂頁看得見。
        postIfHost({ type: 'wallpaper', id })
      },
      setDashboardWidget: (widget, shown) =>
        set((state) => ({ dashboardWidgets: { ...state.dashboardWidgets, [widget]: shown } })),
      setAlbumArt: (albumArt) => set({ albumArt }),
      setMapGrows: (mapGrows) => set({ mapGrows }),
      setHours24: (hours24) => set({ hours24 }),
      setTextSize: (step) => set({ textSize: toTextSize(step) }),
      setReduceTransparency: (reduceTransparency) => set({ reduceTransparency }),
      setEqualizerBand: (band, db) => {
        const equalizer = toEqualizer({ ...useCabin.getState().equalizer, [band]: db })
        set({ equalizer, equalizerCustom: true })
        postEqualizer(true, equalizer)
      },
      chooseEqualizer: (custom) => {
        set({ equalizerCustom: custom })
        postEqualizer(custom, useCabin.getState().equalizer)
      },
      resetEqualizer: () => {
        set({ equalizer: FLAT })
        postEqualizer(useCabin.getState().equalizerCustom, FLAT)
      },
      setBrightness: (level) => set({ brightness: Number.isFinite(level) ? clamp01(level) : 1 }),
      setOemMode: (oemMode) => set({ oemMode }),
      chooseOemMode: (oemMode) => {
        set({ oemMode })
        postIfHost({ type: 'truckStrip', strip: oemMode })
      },
      powerEvent: (event) =>
        set((state) => {
          const next = power(state.power, event)
          // 關電同時收回交給貨車的畫面：下次開電車機自己回來。
          return { power: next, truckScreen: next.phase === 'off' ? false : state.truckScreen }
        }),
      truckScreen: false,
      setTruckScreen: (truckScreen) =>
        set({ truckScreen: truckScreen && useLive.getState().screenLayout !== 'tablet' }),
    }),
    {
      // 教學示範有自己的一份，永不改動玩家的。
      name: IS_DEMO ? 'yestplay.cabin.demo' : 'yestplay.cabin',
      // 2：文字大小級別整體移向較大，舊級別代表另一尺寸，所以由新預設
      // 起步。3：其下加插兩級較小的，舊級別順延兩級仍是同一尺寸。
      version: 3,
      migrate: migratePersisted,
      storage: createJSONStorage(() => localStorage),
      partialize: pickPersisted,
      // 存下的資料來自舊版本（或被改過）：只保留合法的。
      merge: (stored, current) => ({ ...current, ...sanitize(stored as Partial<Persisted> | undefined) }),
    },
  ),
)

function migratePersisted(stored: unknown, version: number): Partial<Persisted> {
  const kept = (stored ?? {}) as Partial<Persisted>
  if (version < 2) return { ...kept, textSize: DEFAULT_TEXT_SIZE }
  if (version < 3 && typeof kept.textSize === 'number') {
    return { ...kept, textSize: kept.textSize + STEPS_ADDED_BELOW }
  }
  return kept
}

function pickPersisted(state: CabinState): Persisted {
  return {
    navigation: state.navigation,
    appearanceMode: state.appearanceMode,
    wallpaperId: state.wallpaperId,
    dashboardWidgets: state.dashboardWidgets,
    albumArt: state.albumArt,
    mapGrows: state.mapGrows,
    hours24: state.hours24,
    textSize: state.textSize,
    reduceTransparency: state.reduceTransparency,
    brightness: state.brightness,
  }
}

/** 存下的導航是否可用；基地畫面缺失時按路線推斷（舊版本未記下它）。 */
function sanitizeNavigation(stored: NavigationState): NavigationState {
  const { route, recents, base } = stored
  return {
    route,
    recents: recents.filter(isReleasedApp),
    base: base === 'home' || base === 'dashboard' ? base : route.kind === 'home' ? 'home' : 'dashboard',
  }
}

function sanitize(stored: Partial<Persisted> | undefined): Partial<Persisted> {
  if (!stored) return {}
  const result: Partial<Persisted> = {}
  if (stored.navigation && isRoute(stored.navigation.route) && Array.isArray(stored.navigation.recents)) {
    result.navigation = sanitizeNavigation(stored.navigation)
  }
  if (stored.appearanceMode === 'auto' || stored.appearanceMode === 'dark' || stored.appearanceMode === 'light') {
    result.appearanceMode = stored.appearanceMode
  }
  // 任何 id 都收：玩家自己的桌布要等主機列出才知道，找不回的顯示預設。
  if (typeof stored.wallpaperId === 'string') result.wallpaperId = stored.wallpaperId
  if (typeof stored.dashboardWidgets === 'object' && stored.dashboardWidgets !== null) {
    const widgets = stored.dashboardWidgets as Partial<Record<DashboardWidget, unknown>>
    result.dashboardWidgets = Object.fromEntries(
      DASHBOARD_WIDGETS.map((widget) => [widget, widgets[widget] !== false]),
    ) as Record<DashboardWidget, boolean>
  }
  if (typeof stored.albumArt === 'boolean') result.albumArt = stored.albumArt
  if (typeof stored.mapGrows === 'boolean') result.mapGrows = stored.mapGrows
  if (typeof stored.hours24 === 'boolean') result.hours24 = stored.hours24
  if (stored.textSize !== undefined) result.textSize = toTextSize(stored.textSize)
  if (typeof stored.reduceTransparency === 'boolean') result.reduceTransparency = stored.reduceTransparency
  if (typeof stored.brightness === 'number' && Number.isFinite(stored.brightness)) {
    result.brightness = clamp01(stored.brightness)
  }
  return result
}

function isRoute(route: unknown): route is Route {
  if (typeof route !== 'object' || route === null) return false
  const { kind, app } = route as { kind?: unknown; app?: unknown }
  return kind === 'home' || kind === 'dashboard' || (kind === 'app' && isReleasedApp(app))
}

/** 來自遊戲的即時資料。 */
export interface LiveState {
  telemetry: Telemetry | null
  truck: TruckInfo | null
  /** 玩家的任務（`null`：沒有）。 */
  job: JobInfo | null
  /** 遊戲把車機畫在哪種畫面上；未畫出前為 `null`。 */
  screenLayout: ScreenLayoutId | null
  /** 玩家擁有車庫的城市與總部所在城市（主機未讀存檔前沒有）。 */
  ownedGarages: string[]
  headquarters: string | null
  /** 玩家在用 HVT 的地圖，車機不容許：要用哪種遊戲語言說明。`null`：不是，或未知道。 */
  hvtMap: { language: string | null } | null
  /** 遊戲語言（其 `g_lang_init`，例如 `tr_tr`；主機未讀到前為 `null`）。 */
  gameLanguage: string | null
  /** 玩家在伴隨視窗選的語言，蓋過遊戲的（遊戲代碼）；`null`：跟遊戲。 */
  chosenLanguage: string | null
  /** 玩家檔案開了遊戲時區（其 `g_time_zones`）：時鐘是貨車所在地的時間（state/timeZone.ts）。 */
  timeZones: boolean
  /** 玩家檔案用英里與 mph（其 `g_mph`）：所有速度與距離按它顯示；否則公里與 km/h。 */
  mph: boolean
  /**
   * 貨車所在地時鐘與遊戲時間相差多少分鐘：開了時區就是所在國時區的
   * 偏移，否則 0（state/timeZone.ts）。所有顯示的時鐘都加上它（`cabClock`）。
   */
  clockShift: number
  /**
   * 遊戲 GPS 規劃的路線（`null`：沒有）：地圖節點、每節點離目的地還剩
   * 多少（按遊戲計距離的方式）、穿過路口的走法與轉向（按起點節點，
   * 主機找到之後）、在道路節點上偏右多少（在行車的那邊車道上）。
   */
  route: {
    id: number
    nodes: RouteNode[]
    distances: number[]
    /** 每節點在遊戲裏的高度，米。 */
    heights: number[]
    paths: ReadonlyMap<number, Point[]>
    maneuvers: Maneuver[]
    shifts: ReadonlyMap<number, number>
    /** 行車線高亮的可用車道集合（主機判定，未證明路段不給）。 */
    laneGuides: LaneGuide[]
  } | null
  /** 路線上下一個在貨車前方的節點。 */
  routeNext: number
  /** 玩家在路線上的停靠點：其地圖節點在路線中的索引，升序。 */
  routeStops: readonly number[]
  /**
   * 為 `routes` 請求 `id` 已讀到的候選路線，按次序排列，畫法跟遊戲
   * 路線一樣。
   */
  offeredLines: { id: number; lines: (Point[] | undefined)[] } | null
  /** 遊戲視窗是否顯示中，不論前後（沒有遊戲時當作顯示中）。 */
  gameShown: boolean
  /** 遊戲選單已消失但仍暫停中（音樂那時就回來，不等 1.5 秒後）。 */
  menuGone: boolean
  /** 最近在遊戲按下的綁定鍵，以及至今按了多少次（每次按下都是新的一次）。 */
  keybind: { action: KeybindAction; count: number } | null
  /** 遊戲是否在 TruckersMP 下運行。 */
  truckersmp: boolean
  /** 運行的是哪個遊戲（`null`：未知道）：只有該遊戲的伺服器是玩家的。 */
  truckersmpGame: 'ets2' | 'ats' | null
  /** TruckersMP 下主機最後告知的周邊玩家（`null`：沒有）。 */
  nearby: Nearby | null
  /** 主機最後告知的音樂頻譜（設定 › 等化器用的，`HostMessage` 的 `spectrum`）。 */
  spectrum: readonly number[]
  /** 主機在畫畫面的游標（`cursor` 訊息）：那時頁面不畫自己的。 */
  cursorByHost: boolean
  /** 重疊的音樂／影片應用哪些在主畫面顯示（伴隨視窗自訂頁）。 */
  appsShown: AppShow
}

/**
 * TruckersMP 下玩家周邊的玩家，來自其 SDK：遊戲伺服器 id、玩家自己
 * 在伺服器上的編號、其他人（編號、世界 x 與 z、朝向以圈計），
 * 以及它何時到達（頁面時鐘，毫秒）。
 */
export interface Nearby {
  server: number
  local: number
  players: [id: number, x: number, z: number, heading: number][]
  at: number
}

export const useLive = create<LiveState>()(() => ({
  telemetry: null,
  truck: previewTruck(),
  job: null,
  screenLayout: previewLayout(),
  ownedGarages: [],
  headquarters: null,
  hvtMap: null,
  gameLanguage: null,
  chosenLanguage: null,
  timeZones: false,
  mph: false,
  clockShift: 0,
  route: null,
  routeNext: 0,
  routeStops: [],
  offeredLines: null,
  gameShown: true,
  menuGone: false,
  keybind: null,
  truckersmp: false,
  truckersmpGame: null,
  nearby: null,
  spectrum: [],
  cursorByHost: false,
  appsShown: ALL_APPS_SHOWN,
}))

function previewParam(name: string): string | null {
  return new URLSearchParams(location.search).get(name)
}

/** 純瀏覽器預覽沒有遊戲報告貨車：`?truck=scania.s_2016` 就駕駛那部（用它的畫面設定檔）。 */
function previewTruck(): TruckInfo | null {
  if (isInHost()) return null
  const model = previewParam('truck')
  if (!model) return null
  const brandId = model.split('.')[0]
  return { brandId, brand: brandId, id: `vehicle.${model}`, name: model }
}

/** 純瀏覽器預覽沒有遊戲報告畫面：`?layout=scania-2025` 代替它。 */
function previewLayout(): ScreenLayoutId | null {
  if (isInHost()) return null
  const layout = previewParam('layout')
  return isScreenLayoutId(layout) ? layout : null
}

/**
 * 把主機訊息餵進各 store，並告訴主機車機是否開在貨車畫面上（頁面
 * 連上時，以及每次開關時）。回傳取消訂閱函數；啟動時呼叫一次。
 * 電源時序跟隨貨車電門，只在電門變化時才變。
 */
export function connectHost(now: () => number = () => performance.now()): () => void {
  const stopMessages = subscribeHostMessages(receiveHostMessage(now))

  const reportOpen = () => postToHost({ type: 'yestplay', open: !useCabin.getState().truckScreen })
  reportOpen()
  // 畫面亮度，給主機按它縮放畫格光線：連上時報一次，其後每次變化再報。
  const reportBrightness = () => postToHost({ type: 'brightness', level: useCabin.getState().brightness })
  reportBrightness()
  const stopReports = useCabin.subscribe((state, previous) => {
    if (state.truckScreen !== previous.truckScreen) reportOpen()
    if (state.brightness !== previous.brightness) reportBrightness()
  })

  // 選取的欄位，給玩家自己的鍵盤打字（主機轉交遊戲插件）。
  const reportSelection = () => postToHost({ type: 'typing', selection: useKeyboard.getState().selection })
  reportSelection()
  const stopSelections = useKeyboard.subscribe((state, previous) => {
    if (state.selection !== previous.selection) reportSelection()
  })

  return () => {
    stopMessages()
    stopReports()
    stopSelections()
  }
}

/** 遙測到達：存下它；電門變了才推動電源時序。 */
function receiveTelemetry(data: Telemetry, now: () => number): void {
  const previous = useLive.getState().telemetry
  useLive.setState({ telemetry: data })
  if (previous?.electricEnabled !== data.electricEnabled) {
    // 平板不是貨車的畫面：開機不顯示品牌。
    const truckScreen = useLive.getState().screenLayout !== 'tablet'
    useCabin.getState().powerEvent({ type: 'electrics', on: data.electricEnabled, at: now(), truckScreen })
  }
}

/** 主機送來的節點元組（x、z、前向 x、前向 z，其後還有距離與高度）變路線節點。 */
function toRouteNode([x, z, fx, fz]: readonly number[]): RouteNode {
  return { position: [x, z], forward: [fx, fz] }
}

function receiveHostMessage(now: () => number): (message: HostMessage) => void {
  return (message) => {
    switch (message.type) {
      case 'telemetry':
        receiveTelemetry(message.data, now)
        break
      case 'truck':
        useLive.setState({ truck: hasTruck(message.data) ? message.data : null })
        break
      case 'job':
        useLive.setState({ job: message.data.active ? message.data : null })
        break
      case 'garages':
        useLive.setState({ ownedGarages: message.owned, headquarters: message.headquarters })
        break
      case 'routeAnswer':
        receiveRouteAnswer(message.id, message.answer)
        break
      case 'routes':
        receiveRoutes(message.id, message.routes)
        break
      case 'offeredWays': {
        const known = useLive.getState().offeredLines
        const lines = known?.id === message.id ? [...known.lines] : []
        const nodes = message.nodes.map(toRouteNode)
        lines[message.index] = restLine(routeSpans(nodes, new Map(message.paths), new Map(message.shifts)), -1)
        useLive.setState({ offeredLines: { id: message.id, lines } })
        break
      }
      case 'followed':
        receiveFollowed(message.id, message.follows, message.answer)
        break
      case 'detours':
        receiveDetours(message.id, message.seconds)
        break
      case 'typed':
        for (const event of message.events) useKeyboard.getState().typed(event)
        break
      case 'typingState':
        useKeyboard.setState({ physical: message.state })
        break
      case 'mapBlock':
        useLive.setState({
          hvtMap: message.hvt ? { language: message.language } : null,
          gameLanguage: message.language,
        })
        break
      case 'timeZones':
        useLive.setState({ timeZones: message.on })
        break
      case 'units':
        if (message.mph !== null) useLive.setState({ mph: message.mph })
        break
      case 'route': {
        // 重算保留舊引導至新 routePaths 到達：不先清 maneuvers／
        // laneGuides／paths／shifts，routeNext 不歸零（夾在新節點
        // 範圍內），免重算瞬間箭頭、綠帶與轉向卡一齊消失跳變。
        // 路線取消（id／nodes 為 null）才全清。
        const previous = useLive.getState()
        const keep = message.id !== null && message.nodes !== null ? previous.route : null
        useLive.setState({
          route:
            message.id === null || message.nodes === null
              ? null
              : {
                  id: message.id,
                  nodes: message.nodes.map(toRouteNode),
                  distances: message.nodes.map((node) => node[4]),
                  heights: message.nodes.map((node) => node[5]),
                  paths: keep?.paths ?? new Map(),
                  maneuvers: keep?.maneuvers ?? [],
                  shifts: keep?.shifts ?? new Map(),
                  laneGuides: keep?.laneGuides ?? [],
                },
          routeNext:
            message.id === null || message.nodes === null
              ? 0
              : Math.min(previous.routeNext, Math.max(message.nodes.length - 1, 0)),
          routeStops: keep ? previous.routeStops : [],
        })
        break
      }
      case 'routeStops':
        if (useLive.getState().route?.id === message.id) useLive.setState({ routeStops: message.stops })
        break
      case 'routePaths': {
        const route = useLive.getState().route
        if (route?.id !== message.id) break
        const maneuvers = message.maneuvers.map(([node, turn, angle, exit]) => ({
          node,
          turn: turn as TurnKind,
          angle,
          exit,
        }))
        const shifts = new Map(message.shifts ?? [])
        useLive.setState({
          route: { ...route, paths: new Map(message.paths), maneuvers, shifts, laneGuides: laneGuidesOf(message.lanes) },
        })
        break
      }
      case 'routeNext':
        useLive.setState({ routeNext: message.next })
        break
      case 'screen':
        // 這版介面未認識的佈局（較新的插件）當作沒有設定檔的畫面。
        useLive.setState({ screenLayout: isScreenLayoutId(message.layout) ? message.layout : null })
        break
      case 'settings': {
        const cabin = useCabin.getState()
        cabin.setOemMode(message.truckStrip === 'off' ? 'off' : 'auto')
        if (message.wallpaper) useCabin.setState({ wallpaperId: message.wallpaper })
        // 在車機設定保存桌布之前已在這裏選了的：現在補存。
        else if (cabin.wallpaperId !== DEFAULT_WALLPAPER_ID) postToHost({ type: 'wallpaper', id: cabin.wallpaperId })
        useCabin.setState({
          equalizer: toEqualizer(message.equalizer),
          equalizerCustom: message.equalizerCustom === true,
          mapBuildings: message.buildings !== false,
          mapRoads: message.roads !== false,
        })
        useLive.setState({
          chosenLanguage: typeof message.language === 'string' ? message.language : null,
          appsShown: toAppShow(message.apps),
        })
        setIcons({
          iconSet: message.iconSet ?? null,
          iconStyle: isIconStyle(message.iconStyle) ? message.iconStyle : 'auto',
        })
        break
      }
      case 'spectrum':
        useLive.setState({ spectrum: message.bars })
        break
      case 'cursor':
        useLive.setState({ cursorByHost: message.host })
        break
      case 'customize':
        useLooks.setState({ custom: { wallpapers: message.wallpapers, iconSets: message.iconSets } })
        break
      case 'yestplay':
        useCabin.getState().setTruckScreen(!message.open)
        break
      case 'youtube':
        receiveState(message.state)
        break
      case 'gameShown':
        useLive.setState({ gameShown: message.shown })
        break
      case 'menuGone':
        useLive.setState({ menuGone: message.gone })
        break
      case 'keybind':
        useLive.setState((live) => ({ keybind: { action: message.action, count: (live.keybind?.count ?? 0) + 1 } }))
        break
      case 'truckersmp':
        useLive.setState({
          truckersmp: message.on,
          truckersmpGame: message.game ?? null,
          ...(message.on ? {} : { nearby: null }),
        })
        break
      case 'nearby':
        useLive.setState({
          nearby:
            message.server === null || message.local === null
              ? null
              : { server: message.server, local: message.local, players: message.players, at: now() },
        })
        break
      case 'game':
        // 遊戲關閉：畫面如電門關閉般熄滅（保留的應用隨之而去），
        // 下個遊戲的第一份遙測重新開電。
        if (!message.running) {
          useLive.setState({ telemetry: null })
          useCabin.getState().powerEvent({ type: 'electrics', on: false, at: now() })
        }
        break
      case 'youtubeAccount':
        useYouTube.setState({ account: { signedIn: message.signedIn, avatar: message.avatar } })
        break
      case 'youtubeSignIn':
        useYouTube.setState({ signingIn: message.open })
        break
      case 'map':
        receiveMapFolder(message.folder, message.built)
        break
      case 'spotify':
        receiveSpotifyState(message.signedIn, message.playing, message.signingIn)
        break
      case 'spotifyAnswer':
        receiveSpotifyAnswer(message)
        break
      case 'spotifyPlayback':
        receivePlayback(message.playback)
        break
      case 'appleMusic':
        useAppleMusic.setState({
          signedIn: message.signedIn,
          playing: message.playing,
          signingIn: message.signingIn,
          avatar: message.avatar,
        })
        break
      case 'appleMusicAnswer':
        receiveAppleMusicAnswer(message)
        break
      case 'appleMusicPlayback':
        receiveAppleMusicPlayback(message.playback)
        break
      case 'youtubeMusic':
        receiveYouTubeMusicState(message)
        break
      case 'youtubeMusicAnswer':
        receiveYouTubeMusicAnswer(message)
        break
      case 'youtubeMusicPlayback':
        receiveYouTubeMusicPlayback(message.playback)
        break
      case 'youtubeAnswer': {
        const { type: _, id, ...answer } = message
        receiveAnswer(id, answer)
        break
      }
    }
  }
}

let latestNavigation = 0

/**
 * 如玩家般導航，帶動畫判定：應用由打開它的圖標（`origin`）長出來，
 * 關閉時縮回主畫面或側欄圖標；主畫面與儀表板互換（state/launch.ts）。
 *
 * 如觸控屏一樣，每次按下都算數、最後一次是看到的：動畫中按下會令它
 * 立即完成，被後來按下超越的即時套用，最後一次才播動畫。
 */
export function go(action: NavigationAction, origin: LaunchOrigin | null = null): void {
  const id = ++latestNavigation
  afterRunningTransition(() => {
    const cabin = useCabin.getState()
    const before = cabin.navigation.route
    const after = navigate(cabin.navigation, action).route
    // 被後來的按下超越、無可改變、或主畫面與儀表板互換（由 CabinApp
    // 的 `Screens` 即時動畫）：不做 View Transition。
    const betweenBases = before.kind !== 'app' && after.kind !== 'app'
    if (id !== latestNavigation || routeKey(after) === routeKey(before) || betweenBases) {
      cabin.navigate(action)
      return
    }
    animateNavigation(launchFor(before, after, origin), () => useCabin.getState().navigate(action))
  })
}

/**
 * 疊包次序自檢：行車線包須疊在紅綠燈包之後（其 liveMap／style
 * 是紅綠燈版的超集）。疊錯時 liveMap／style 被紅綠燈版覆蓋，
 * 行車線圖層靜默消失——本檔（store.ts）不被紅綠燈包覆蓋，
 * 故檢查與提示放在這裏：地圖已被紅綠燈自檢查過（liveMap 設
 * __yuhelmTrafficMapSeen）但行車線來源／圖層遲遲未出現
 * （__yuhelmLaneMapSeen 未真），便在畫面下方常駐提示，不靜默
 * 降級。地圖未建立時不判定，免未開地圖便誤報。
 */
function watchLaneStack(): void {
  if (typeof window === 'undefined' || typeof document === 'undefined') return
  let trafficSeenAt: number | null = null
  let pill: HTMLDivElement | null = null
  window.setInterval(() => {
    const flags = window as unknown as Record<string, unknown>
    if (flags.__yuhelmTrafficMapSeen === true && trafficSeenAt === null) trafficSeenAt = Date.now()
    const fault = laneStackFault({
      trafficSeenAt,
      laneSeen: flags.__yuhelmLaneMapSeen === true,
      now: Date.now(),
    })
    if (fault && !pill) {
      const language = useLive.getState().chosenLanguage ?? useLive.getState().gameLanguage ?? ''
      pill = document.createElement('div')
      pill.setAttribute('role', 'alert')
      pill.textContent = language.startsWith('zh')
        ? '行車線圖層缺失，可能疊包次序錯誤：請先疊紅綠燈包，再疊行車線包，然後完全重開 companion'
        : 'Lane guidance layer missing — the packs may have been applied in the wrong order: apply the traffic-light pack first, then the lane pack, and fully restart the companion'
      pill.style.cssText =
        'position:fixed;left:26px;bottom:86px;z-index:9999;max-width:72%;padding:14px 20px;border-radius:16px;background:#f5a623;color:#241a02;font-weight:800;font-size:22px;pointer-events:none'
      document.body.appendChild(pill)
    } else if (!fault && pill) {
      pill.remove()
      pill = null
    }
  }, 2000)
}
watchLaneStack()
