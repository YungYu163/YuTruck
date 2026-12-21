import type { GameCheck, GameInfo, InstallReport, SetupState } from './setup'
import type { Customizations } from '../shared/customize'
import type { Added } from './customize'
import type { HostStatus, MapStatus } from './useHostStatus'
import type { Settings } from './useSettings'

/**
 * YestPlay 預覽替身
 * ------------------
 * 在普通瀏覽器開啟 companion 時，bridge.ts 會動態載入這個模組，
 * 由它假扮桌面程式回覆各頁面的查詢，讓介面不必連接真程式或遊戲
 * 也能開發與檢查。這裡的一切只存在於預覽，正式程式不會用到。
 *
 * 要預覽哪一種處境，寫在網址的 query 參數裡：
 *
 * - `?onboarding`：首次啟動，設定流程由頭開始，尚未安裝到任何遊戲。
 * - `?ats`：同時裝有 American Truck Simulator（兩款遊戲都已設定好，
 *   或在首次設定中一併找到）；`?ats=found` 則是只找到 ATS、
 *   實際只設定好 ETS2（例如在支援 ATS 之前已經用開 YestPlay 的玩家）。
 * - `?game=off|on|live|unsupported`：遊戲未啟動、已啟動但駕駛室
 *   螢幕未顯示、螢幕正在顯示，或玩家身處不支援顯示的貨車。
 *   不寫這個參數時當作 `live`。
 * - `?map=building|ready|waiting|stopped|memory|failed`：地圖的狀態。
 *   `building` 會隨時間推進到完成；`stopped` 表示準備工作因遊戲
 *   啟動而中斷；不寫或寫其他值當作已就緒。
 * - `?custom`：玩家自備了桌布與圖示集（再新增時會多出檔案，
 *   並有一個檔案被略過）。
 * - `?leftOut`：正在遊玩的玩家檔案，其地圖製作時略過了一個
 *   讀不懂的地圖模組。
 * - `?elevated`：遊戲以系統管理員身分執行，YestPlay 讀不到
 *   路線、導航與天氣。
 * - `?updated`（或 `?updated=admin`）：自上次設定後 YestPlay 已更新，
 *   新外掛程式要待遊戲關閉後才放入（`admin` 時要先取得
 *   Windows 的許可）。
 * - `?coach=26`：身處一輛客車，乘客的娛樂系統經 26 個喇叭播放。
 * - `?lang=xx`：設定狀態裡回報的語言。
 * - `?others=ready`：另一個玩家檔案的地圖也已製作完成
 *   （重新準備地圖時，兩個檔案都可供挑選）。
 */

// ---------------------------------------------------------------------------
// 網址參數：整個預覽期間固定不變，先一次讀好
// ---------------------------------------------------------------------------

const params = new URLSearchParams(location.search)
const hasParam = (name: string) => params.has(name)
const paramValue = (name: string) => params.get(name)

const gameParam = paramValue('game') ?? 'live'
const gameIsOff = gameParam === 'off'
const screenIsLive = gameParam === 'live'
const truckUnsupported = gameParam === 'unsupported'
const firstRun = hasParam('onboarding')

// ---------------------------------------------------------------------------
// 假的遊戲與設定狀態
// ---------------------------------------------------------------------------

function fakeGame(kind: GameInfo['kind'], folder: string, version: string, tested: boolean, dlcs: number): GameInfo {
  return {
    kind,
    dir: `C:\\Program Files (x86)\\Steam\\steamapps\\common\\${folder}`,
    foundBy: 'steam',
    version,
    tested,
    dlcs,
  }
}

const ETS2 = fakeGame('ets2', 'Euro Truck Simulator 2', '1.61.1.9', true, 34)
const ATS = fakeGame('ats', 'American Truck Simulator', '1.61.3.18', false, 51)

// 找到的遊戲：有 ?ats 才連 ATS 一併出現。
const foundGames: GameInfo[] = hasParam('ats') ? [ETS2, ATS] : [ETS2]

// 首次啟動時尚未安裝到任何遊戲，要待設定流程完成安裝才有。
const setupState: SetupState = {
  finished: !firstRun,
  game: firstRun ? null : ETS2,
  games: firstRun ? [] : paramValue('ats') === 'found' ? [ETS2] : foundGames,
  found: foundGames,
  updated: hasParam('updated'),
  outdated: hasParam('updated') && !firstRun ? [ETS2] : [],
  gameRunning: !gameIsOff,
  language: paramValue('lang'),
}

// ---------------------------------------------------------------------------
// 假的設定（玩家在預覽中改動後，這裡跟著變）
// ---------------------------------------------------------------------------

function initialSettings(): Settings {
  // 五個快捷鍵順序固定：音量減、播放／暫停、音量加、亮度減、亮度加，
  // 依次配數字鍵 1 至 5，都要配合互動鍵使用。
  const bindNames = ['volumeDown', 'playPause', 'volumeUp', 'brightnessDown', 'brightnessUp'] as const
  const keybinds = Object.fromEntries(
    bindNames.map((name, index) => [name, { key: 0x31 + index, withInteractionKey: true }]),
  ) as Settings['keybinds']

  return {
    interaction: { key: 0xa4, mode: 'hold', sensitivity: 1.4 },
    keybinds,
    screen: { truckStrip: 'auto', frameRate: 'fps60' },
    look: { wallpaper: null, iconSet: null, iconStyle: 'auto' },
    graphics: { gpu: null },
    sound: { equalizer: { bass: 0, mid: 0, treble: 0 }, custom: false, coach: 'driver' },
    map: { buildings: true, roads: true, fast: false, perfMode: 'balanced' },
    language: null,
    apps: { music: true, spotify: true, youtube: true, youtubeMusic: true },
  }
}

let currentSettings: Settings = initialSettings()

// ---------------------------------------------------------------------------
// 玩家自備的桌布與圖示集（?custom 時才有，圖檔取自預覽本身的檔案）
// ---------------------------------------------------------------------------

function initialCustomizations(): Customizations {
  if (!hasParam('custom')) return { wallpapers: [], iconSets: [] }
  return {
    wallpapers: [{ id: 'custom:Logo', name: 'Logo', dark: 'yestplay.svg', light: 'yestplay.svg' }],
    iconSets: [
      {
        name: 'Sample icons',
        icons: {
          spotify: { light: 'icons/westplay/spotify.dark.svg', dark: 'icons/westplay/spotify.dark.svg' },
          youtube: { light: null, dark: 'icons/westplay/youtube.light.svg' },
        },
      },
    ],
  }
}

const customizations: Customizations = initialCustomizations()

// ---------------------------------------------------------------------------
// 三個串流服務的登入狀態
// ---------------------------------------------------------------------------

type Service = 'youtube' | 'spotify' | 'appleMusic'

const accounts: Record<Service, boolean | null> & { signingIn: Service | '' } = {
  youtube: true,
  spotify: false,
  appleMusic: false,
  signingIn: '',
}

// ---------------------------------------------------------------------------
// 地圖狀態：起點由 ?map 決定，製作中會隨每秒的狀態推送推進
// ---------------------------------------------------------------------------

const mapStarters = new Map<string, () => MapStatus>([
  ['building', () => ({ state: 'building', done: 0.05, stage: 'reading' })],
  ['waiting', () => ({ state: 'waitingForGame' })],
  ['stopped', () => ({ state: 'waitingForGame', stopped: true })],
  ['memory', () => ({ state: 'waitingForMemory', needed: 3_500_000_000, free: 2_140_000_000 })],
  [
    'failed',
    () => ({
      state: 'failed',
      error: 'The map couldn’t be read: def/world/road_look.sii is missing.',
    }),
  ],
])

let currentMap: MapStatus = (mapStarters.get(paramValue('map') ?? '') ?? (() => ({ state: 'ready' }) as MapStatus))()

// 駕駛室螢幕是否開啟；只有螢幕正在顯示時才有意義。
let cabOpen: boolean | null = screenIsLive ? true : null

// 一部手提電腦的兩張顯示卡，快的一張排先。
const PRIMARY_ADAPTER = { id: '10de:2860:00000000:161', name: 'NVIDIA GeForce RTX 4070 Laptop GPU' }
const ADAPTERS = [PRIMARY_ADAPTER, { id: '8086:a7a0:00000000:4', name: 'Intel(R) Iris(R) Xe Graphics' }]

// ---------------------------------------------------------------------------
// 事件匯流排：頁面訂閱、預覽推送，做法與真程式的事件一致
// ---------------------------------------------------------------------------

type Listener = (payload: unknown) => void

class EventHub {
  private channels = new Map<string, Set<Listener>>()

  publish(event: string, payload: unknown) {
    this.channels.get(event)?.forEach((listener) => listener(payload))
  }

  listen(event: string, listener: Listener): () => void {
    let channel = this.channels.get(event)
    if (!channel) {
      channel = new Set()
      this.channels.set(event, channel)
    }
    channel.add(listener)
    return () => {
      channel.delete(listener)
    }
  }
}

const hub = new EventHub()

// ---------------------------------------------------------------------------
// 主機狀態：每秒推送一次的完整快照
// ---------------------------------------------------------------------------

function otherProfileMapStatus(): MapStatus {
  // 另一個玩家檔案的地圖：排在正在遊玩的那個之後製作，
  // 或在 ?others=ready 時已經製作完成。
  if (currentMap.state !== 'ready') return { state: 'queued' }
  if (paramValue('others') === 'ready') return currentMap
  return { state: 'building', done: 0.4, stage: 'drawing' }
}

function buildStatus(): HostStatus {
  const chosenAdapter = ADAPTERS.find((adapter) => adapter.id === currentSettings.graphics.gpu)
  const mapReady = currentMap.state === 'ready'

  return {
    webviewVersion: '141.0.3537.71',
    adapter: gameIsOff ? null : PRIMARY_ADAPTER.name,
    // 玩家選定的顯示卡；未選定時用 YestPlay 的選擇，即遊戲的那張。
    cabAdapter: (chosenAdapter ?? PRIMARY_ADAPTER).name,
    gameAdapter: gameIsOff ? null : PRIMARY_ADAPTER.name,
    adapters: ADAPTERS,
    framesPerSecond: screenIsLive ? 58 + Math.round(Math.random() * 3) : 0,
    droppedTotal: screenIsLive ? 3 : 0,
    gameConnected: !gameIsOff,
    game: gameIsOff ? null : 'ets2',
    screenDrawing: screenIsLive,
    // ?game=unsupported：身處 YestPlay 不會顯示的貨車。
    truckSupported: truckUnsupported ? false : screenIsLive ? true : null,
    // ?coach=26：客車乘客系統的喇叭數目。
    coachSpeakers: screenIsLive && hasParam('coach') ? Number(paramValue('coach')) : null,
    gameElevated: !gameIsOff && hasParam('elevated'),
    westplayOpen: screenIsLive ? cabOpen : null,
    youtubeSignedIn: accounts.youtube,
    youtubeSigningIn: accounts.signingIn === 'youtube',
    spotifySignedIn: accounts.spotify,
    spotifySigningIn: accounts.signingIn === 'spotify',
    appleMusicSignedIn: accounts.appleMusic,
    appleMusicSigningIn: accounts.signingIn === 'appleMusic',
    map: currentMap,
    mapFolder: null,
    mapBuilt: mapReady ? Math.floor(Date.now() / 1000) - 3 * 86_400 : null,
    profileMaps: [
      {
        game: 'ets2',
        dir: 'profiles/57657374',
        folder: 'europe-cbf29ce484222325',
        status: currentMap,
        leftOut: mapReady && hasParam('leftOut') ? ['Crni Kal 1.61'] : undefined,
      },
      {
        game: 'ets2',
        dir: 'profiles/54657374',
        folder: 'europe-6350e2ab6a0e4959',
        status: otherProfileMapStatus(),
      },
    ],
    error: null,
  }
}

// 製作地圖的進度門檻：進度未達某門檻時，仍處於該門檻對應的階段。
const MAP_STAGES: ReadonlyArray<readonly [number, 'reading' | 'drawing' | 'tiles' | 'saving']> = [
  [0.15, 'reading'],
  [0.6, 'drawing'],
  [0.95, 'tiles'],
  [1, 'saving'],
]

function advanceMap() {
  if (currentMap.state !== 'building') return
  const done = Math.min(1, currentMap.done + 0.012)
  if (done >= 1) {
    currentMap = { state: 'ready' }
    return
  }
  const stage = MAP_STAGES.find(([limit]) => done < limit)?.[1] ?? 'saving'
  currentMap = { state: 'building', done, stage }
}

// 與真程式一樣，狀態約每秒推送一次；製作中的地圖同時往前推進。
setInterval(() => {
  advanceMap()
  hub.publish('host-status', buildStatus())
}, 1000)

export function subscribe(event: string, handler: (payload: unknown) => void): () => void {
  const unsubscribe = hub.listen(event, handler)
  // 訂閱主機狀態的頁面不用等足一秒，先即時收到一份。
  if (event === 'host-status') setTimeout(() => handler(buildStatus()), 50)
  return unsubscribe
}

// ---------------------------------------------------------------------------
// 回覆的小工具
// ---------------------------------------------------------------------------

/** 隔一會才回覆，模仿真程式處理指令所需的時間。 */
const respond = <T>(value: T, ms = 300) => new Promise<T>((resolve) => setTimeout(() => resolve(value), ms))

function patchLook(change: Partial<Settings['look']>) {
  currentSettings = { ...currentSettings, look: { ...currentSettings.look, ...change } }
  hub.publish('settings-changed', currentSettings)
}

/** 登入：服務的視窗「開啟」一會，然後變成已登入。 */
function beginSignIn(service: Service) {
  accounts.signingIn = service
  hub.publish('host-status', buildStatus())
  setTimeout(() => {
    accounts[service] = true
    accounts.signingIn = ''
    hub.publish('host-status', buildStatus())
  }, 2500)
}

function beginSignOut(service: Service) {
  setTimeout(() => {
    accounts[service] = false
    hub.publish('host-status', buildStatus())
  }, 1200)
}

// ---------------------------------------------------------------------------
// 檢查遊戲的假結果
// ---------------------------------------------------------------------------

function truckRows(rows: ReadonlyArray<readonly [string, string, GameCheck['trucks'][number]['fit']]>) {
  return rows.map(([id, name, fit]) => ({ id, name, fit, fromMod: false }))
}

const ETS2_CHECK: GameCheck = {
  game: ETS2,
  dlcs: 34,
  mapDlcs: ['Going East!', 'Scandinavia', 'Vive la France!', 'Italia', 'Beyond the Baltic Sea', 'Iberia'],
  profiles: [
    {
      name: 'Western',
      dir: 'profiles/57657374',
      map: 'europe',
      mapMods: ['ProMods 2.80'],
      unreadable: 0,
      hvtMap: false,
    },
    {
      name: 'Test drive',
      dir: 'profiles/54657374',
      map: 'europe',
      mapMods: [],
      unreadable: 0,
      hvtMap: false,
    },
  ],
  trucks: truckRows([
    ['daf-xf-2021', 'DAF XF 2021', 'ready'],
    ['scania-smart-dash', 'Scania S and R - Smart Dash', 'ready'],
    ['iveco-sway', 'Iveco S-Way', 'ready'],
    ['renault-t-2024', 'Renault T (2024)', 'ready'],
    ['volvo-fh-2021', 'Volvo FH (2021)', 'ready'],
    ['volvo-fh-2024', 'Volvo FH (2024)', 'ready'],
    ['scania-touring', 'Scania Touring', 'ready'],
    ['man-lions-coach-2024', "MAN Lion's Coach (2024)", 'ready'],
    ['any-truck-tablet', 'Any truck – with the YestPlay tablet', 'ready'],
  ]),
  modProblem: null,
  plugin: 'current',
  otherApps: [],
}

/** ATS 的檢查結果（其貨車的螢幕尚未支援）。 */
const ATS_CHECK: GameCheck = {
  ...ETS2_CHECK,
  game: ATS,
  dlcs: 51,
  mapDlcs: ['Nevada', 'Arizona', 'New Mexico', 'Oregon', 'Montana'],
  profiles: [
    { name: 'The Western', dir: 'steam_profiles/546865', map: 'usa', mapMods: [], unreadable: 0, hvtMap: false },
  ],
  trucks: truckRows([
    ['volvo-vnl-2025', 'Volvo VNL (2025)', 'notYet'],
    ['western-star-57x', 'Western Star 57X', 'notYet'],
    ['peterbilt-579', 'Peterbilt 579', 'notInGame'],
    ['any-truck-tablet', 'Any truck – with the YestPlay tablet', 'ready'],
  ]),
}

// ---------------------------------------------------------------------------
// 按鍵名稱：真程式向 Windows 查詢每個鍵的名稱，這裡備好常見的
// ---------------------------------------------------------------------------

const NAMED_KEYS = new Map<number, string>([
  [0x08, 'Backspace'],
  [0x09, 'Tab'],
  [0x0d, 'Enter'],
  [0x20, 'Space'],
  [0x21, 'Page Up'],
  [0x22, 'Page Down'],
  [0x23, 'End'],
  [0x24, 'Home'],
  [0x25, 'Left'],
  [0x26, 'Up'],
  [0x27, 'Right'],
  [0x28, 'Down'],
  [0x2d, 'Insert'],
  [0x2e, 'Delete'],
  [0xa0, 'Shift'],
  [0xa1, 'Right Shift'],
  [0xa2, 'Ctrl'],
  [0xa3, 'Right Ctrl'],
  [0xa4, 'Alt'],
  [0xa5, 'Right Alt'],
])

function keyName(key: number): string | null {
  const named = NAMED_KEYS.get(key)
  if (named !== undefined) return named
  if ((key >= 0x30 && key <= 0x39) || (key >= 0x41 && key <= 0x5a)) return String.fromCharCode(key)
  if (key >= 0x60 && key <= 0x69) return `Num ${key - 0x60}`
  if (key >= 0x70 && key <= 0x87) return `F${key - 0x6f}`
  return null
}

// ---------------------------------------------------------------------------
// 指令表：bridge.ts 傳來的每個指令在這裡都有對應的假回覆
// ---------------------------------------------------------------------------

type Args = Record<string, unknown> | undefined
type Handler = (args: Args) => Promise<unknown>

const handlers = new Map<string, Handler>([
  ['setup_state', () => respond(setupState, 120)],
  ['game_running', () => respond(!gameIsOff, 80)],
  ['check_game', (args) => respond(String(args?.dir).includes('American') ? ATS_CHECK : ETS2_CHECK, 900)],
  ['choose_game_folder', () => respond(null)],
  [
    'install_into_game',
    (args) => {
      // 更新後要放入新外掛程式，而 Windows 許可尚未取得。
      if (paramValue('updated') === 'admin' && !args?.administrator) {
        return respond<InstallReport>({ plugin: { state: 'needsAdministrator' }, modError: null, done: false }, 900)
      }
      setupState.game = ETS2
      setupState.games = foundGames
      return respond<InstallReport>({ plugin: { state: 'installed' }, modError: null, done: true }, 1600)
    },
  ],
  [
    'finish_setup',
    () => {
      setupState.finished = true
      return respond(undefined)
    },
  ],
  ['get_settings', () => respond(currentSettings, 60)],
  ['key_name', (args) => respond(keyName(Number(args?.key)))],
  [
    'update_settings',
    (args) => {
      currentSettings = args?.settings as Settings
      hub.publish('settings-changed', currentSettings)
      return respond(currentSettings, 60)
    },
  ],
  [
    'set_westplay_open',
    (args) => {
      cabOpen = Boolean(args?.open)
      return respond(undefined, 200)
    },
  ],
  [
    'prepare_maps_again',
    (args) => {
      console.info('prepare_maps_again', args)
      // 正在遊玩的檔案的地圖重新製作，進度由每秒的狀態推送帶著走。
      currentMap = { state: 'building', done: 0, stage: 'reading' }
      return respond(undefined, 300)
    },
  ],
  // 三個服務的登入檢查在預覽中無事可做。
  ['youtube_check', () => respond(undefined)],
  ['spotify_check', () => respond(undefined)],
  ['apple_music_check', () => respond(undefined)],
  [
    'youtube_sign_in',
    () => {
      beginSignIn('youtube')
      return respond(undefined)
    },
  ],
  [
    'spotify_sign_in',
    () => {
      beginSignIn('spotify')
      return respond(undefined)
    },
  ],
  [
    'apple_music_sign_in',
    () => {
      beginSignIn('appleMusic')
      return respond(undefined)
    },
  ],
  [
    'open_support_page',
    () => {
      window.open('https://kreosus.com/enes-less', '_blank', 'noopener')
      return respond(undefined)
    },
  ],
  [
    'open_social',
    (args) => {
      const destinations = new Map<unknown, string>([
        ['youtube', 'https://www.youtube.com/@tyraness'],
        ['patreon', 'https://www.patreon.com/c/westmods'],
      ])
      window.open(destinations.get(args?.site) ?? 'https://discord.com/invite/Jt34SmwU6', '_blank', 'noopener')
      return respond(undefined)
    },
  ],
  ['app_log_place', () => respond('C:\\Users\\Player\\Documents\\YestPlay\\logs\\app.log')],
  [
    'youtube_sign_out',
    () => {
      beginSignOut('youtube')
      return respond(undefined)
    },
  ],
  [
    'spotify_sign_out',
    () => {
      beginSignOut('spotify')
      return respond(undefined)
    },
  ],
  [
    'apple_music_sign_out',
    () => {
      beginSignOut('appleMusic')
      return respond(undefined)
    },
  ],
  [
    'uninstall_from_game',
    () =>
      respond(
        { plugin: { state: 'installed' }, modError: null, profilesChanged: 1, profilesFailed: 0, done: true },
        1400,
      ),
  ],
  // 地圖與登入資料的刪除需時，紅色按鈕在此期間會轉動。
  ['remove_data', () => respond(undefined, 2500)],
  [
    'leave_pc',
    () => {
      // 真程式會就此退出；預覽則由首次設定重新開始。
      setTimeout(() => location.assign('/?onboarding'), 400)
      return respond(undefined)
    },
  ],
  ['companion_ready', () => respond(undefined, 0)],
  ['room_held', () => respond(undefined, 0)],
  ['customize_list', () => respond(structuredClone(customizations), 150)],
  [
    'add_wallpapers',
    () => {
      // 選資料夾或選圖片在預覽中沒有分別：選擇器先關閉，
      // 檔案再花一會處理。
      setTimeout(() => hub.publish('customize-adding', null), 400)
      const name = `Sample ${customizations.wallpapers.length + 1}`
      customizations.wallpapers.push({ id: `custom:${name}`, name, dark: 'yestplay.svg', light: 'yestplay.svg' })
      return respond<Added>({ added: [name], problems: [{ file: 'notes.txt', reason: 'notAnImage' }] }, 2400)
    },
  ],
  [
    'add_icon_set',
    () => {
      setTimeout(() => hub.publish('customize-adding', null), 400)
      const name = `Icons ${customizations.iconSets.length + 1}`
      const music = 'icons/westplay/music.dark.svg'
      customizations.iconSets.push({ name, icons: { music: { light: music, dark: music } } })
      return respond<Added>({ added: [name], problems: [{ file: 'Spotify Logo.png', reason: 'unknownName' }] }, 2400)
    },
  ],
  [
    'remove_wallpaper',
    (args) => {
      customizations.wallpapers = customizations.wallpapers.filter((wallpaper) => wallpaper.id !== args?.id)
      if (currentSettings.look.wallpaper === args?.id) patchLook({ wallpaper: null })
      return respond(undefined)
    },
  ],
  [
    'remove_icon_set',
    (args) => {
      customizations.iconSets = customizations.iconSets.filter((set) => set.name !== args?.name)
      if (currentSettings.look.iconSet === args?.name) patchLook({ iconSet: null })
      return respond(undefined)
    },
  ],
])

export function answer(command: string, args?: Record<string, unknown>): Promise<unknown> {
  const handler = handlers.get(command)
  if (!handler) return Promise.reject(new Error(`preview: no answer for ${command}`))
  return handler(args)
}
