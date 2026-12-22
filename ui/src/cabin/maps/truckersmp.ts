import { create } from 'zustand'
import { useLive } from '../state/store'
import {
  type Area,
  areaQuery,
  around,
  type FeedPlayer,
  feedClock,
  type OtherPlayer,
  otherPlayers,
  ownId,
  type PathPoint,
  pathDistance,
  readFeed,
  type Sample,
  selfOnPath,
  withRead,
} from './truckersmpFeed'

export type { Area, OtherPlayer } from './truckersmpFeed'

/**
 * TruckersMP 其他玩家的車輛，供地圖顯示與路線交通估計使用。
 *
 * 資料來自 TruckersMP 自家即時地圖（map.truckersmp.com）所讀的來源：
 * 某伺服器地圖某一範圍內被追蹤的玩家，附遊戲座標（來源的 X 即遊戲 x，
 * Y 即遊戲 z）、朝向（遊戲朝向的弧度值）與伺服器內編號。
 * 名字等其餘欄位讀取時即丟棄，只留每輛車的位置、朝向、移動與編號——
 * 編號用來量度移動，也用來剔除玩家自己的車。
 *
 * 只讀畫面用得上的範圍：每隔數秒讀地圖正在顯示的範圍（由地圖經 setMapView 告知）
 * 與玩家自身周邊；有路線供選擇期間，另定期讀該路線的走廊範圍（setRouteCorridor）
 * 以估計交通。玩家在哪台伺服器，優先以 TruckersMP SDK 報的為準；SDK 未報時，
 * 在現行遊戲的伺服器中找「有玩家自己那輛車」的一台：位置與朝向都吻合玩家
 * 歷史軌跡（selfOnPath）、而且只在一台上吻合才算數——只看附近有沒有車的話，
 * 人最多的第一台伺服器幾乎對誰都「吻合」。每次讀取都會重新核實。
 *
 * 只有主機表示遊戲正以 TruckersMP 運行時，頁面才會讀取。
 */

// ---------------------------------------------------------------------------
// 資料來源與節奏
// ---------------------------------------------------------------------------

const AREA_ENDPOINT = 'https://tracker.ets2map.com/v3/area'
const SERVERS_ENDPOINT = 'https://truckersmp.krashnz.com/servers'

/** 地圖顯示範圍的讀取間隔：每 3 秒。玩家近處的車由 TruckersMP SDK 即時提供，
 * 這裏讀的只是較遠的車，地圖在兩次讀取之間平滑移動即可。 */
const POLL_INTERVAL_MS = 3000
/** 每隔多少次讀取，順帶讀一次供選擇路線的走廊（即每 6 秒：交通變化慢）。 */
const CORRIDOR_POLL_EVERY = 2
/** 沒有畫面顯示地圖時，每隔多少次讀取才讀玩家周邊（即每 6 秒，確認仍在同一伺服器）。 */
const SURROUNDINGS_POLL_EVERY = 2
/** 玩家車輛四邊各伸出的米數：找伺服器在這範圍內找，這範圍也恆常讀取。 */
const AROUND_OWN_TRUCK_M = 1000
/** 在任何伺服器都找不到玩家車輛時，隔多久再找。 */
const SEARCH_RETRY_MS = 15000
/** 玩家車輛在多於一台伺服器上吻合時，隔多久再找（別台伺服器的車恰好停在同一位置，
 * 玩家一移動便能分辨）。 */
const AMBIGUOUS_RETRY_MS = 5000
/** 玩家自己車輛的歷史軌跡保留多久（毫秒）、多久記一個時刻（毫秒）。 */
const OWN_PATH_KEPT_MS = 30000
const OWN_PATH_SAMPLE_MS = 250
/** 資料來源連不上時，上次讀數還能沿用多久（毫秒）；超過便不再顯示其他車輛。 */
const STALE_READ_KEPT_MS = 30000
/** 連續多少次讀不到玩家自己的車（或離得太遠），便重新找伺服器（可能已換伺服器）。 */
const OWN_TRUCK_MISS_LIMIT = 3

// ---------------------------------------------------------------------------
// 狀態
// ---------------------------------------------------------------------------

interface TruckersMpState {
  /** 玩家所在伺服器在資料來源中的地圖編號（null：未知）。 */
  server: number | null
  /** 玩家自己在該伺服器的編號。 */
  self: number | null
  /** 上次讀取顯示範圍時，資料中最新的定位時間（秒）。 */
  newest: number
  /** 顯示範圍內每輛其他車輛的最近位置（地圖延遲數秒在兩點之間繪製，求平滑）；
   * clock 為資料時鐘與頁面時鐘的差距（秒；null：未知）。 */
  tracks: Map<number, Sample[]>
  clock: number | null
  /** 供選擇路線沿途的其他玩家（其走廊範圍），最近一次讀數。 */
  along: OtherPlayer[]
  /** 駕駛中前方路線沿途的其他玩家（其走廊範圍），最近一次讀數。 */
  aheadAlong: OtherPlayer[]
  /** 畫面正在顯示的地圖範圍（null：沒有畫面顯示）、供選擇路線的走廊、
   * 以及駕駛中前方路線的走廊（沒有供選擇路線時才讀：預覽的交通優先）。 */
  view: Area | null
  corridor: Area | null
  ahead: Area | null
}

export const useTruckersMp = create<TruckersMpState>(() => ({
  server: null,
  self: null,
  newest: 0,
  tracks: new Map(),
  clock: null,
  along: [],
  aheadAlong: [],
  view: null,
  corridor: null,
  ahead: null,
}))

/** 畫面現在顯示的地圖範圍（null：沒有畫面顯示）：地圖移動時主動告知。 */
export function setMapView(view: Area | null) {
  useTruckersMp.setState({ view })
}

/** 現在供選擇的路線走廊，其交通需要讀取（null：沒有路線供選擇）。 */
export function setRouteCorridor(corridor: Area | null) {
  useTruckersMp.setState(corridor ? { corridor } : { corridor: null, along: [] })
}

/** 駕駛中前方路線的走廊，其交通需要讀取（null：沒有路線，
 * 或並非在 TruckersMP 下駕駛該路線）。 */
export function setRouteAhead(ahead: Area | null) {
  useTruckersMp.setState(ahead ? { ahead } : { ahead: null, aheadAlong: [] })
}

/** 清空與某台伺服器綁定的狀態（換伺服器、停止跟隨、認不出自己時共用）。 */
function clearedSession() {
  return { server: null, self: null, tracks: new Map(), along: [], aheadAlong: [] }
}

// ---------------------------------------------------------------------------
// 抓取
// ---------------------------------------------------------------------------

/** 同時容納兩個範圍的最小矩形。 */
function boundingUnion(a: Area, b: Area): Area {
  return [Math.min(a[0], b[0]), Math.min(a[1], b[1]), Math.max(a[2], b[2]), Math.max(a[3], b[3])]
}

async function fetchJson(url: string): Promise<unknown> {
  const response = await fetch(url, { cache: 'no-store', signal: AbortSignal.timeout(8_000) })
  if (!response.ok) throw new Error(`${response.status}`)
  return response.json()
}

/** 某遊戲（null：不分遊戲）現正運行的伺服器：各自的 id（SDK 所用的編號）
 * 與在資料來源中的地圖編號。ETS2 的 ProMods 伺服器算 ETS2
 * （清單中其 game 寫作 promods）。 */
async function listServers(game: 'ets2' | 'ats' | null): Promise<{ id: number; map: number }[]> {
  const answer = (await fetchJson(SERVERS_ENDPOINT)) as {
    servers?: { id?: unknown; map?: unknown; status?: unknown; game?: unknown }[]
  }
  const acceptedGames = game === 'ats' ? ['ats'] : game === 'ets2' ? ['ets2', 'promods'] : null
  return (answer.servers ?? [])
    .filter((server) => server.status === true && typeof server.id === 'number' && typeof server.map === 'number')
    .filter((server) => !acceptedGames || (typeof server.game === 'string' && acceptedGames.includes(server.game)))
    .map((server) => ({ id: server.id as number, map: server.map as number }))
}

/** 讀某伺服器地圖上某範圍內的車輛。 */
const fetchArea = async (map: number, area: Area) =>
  readFeed(await fetchJson(`${AREA_ENDPOINT}?${areaQuery(area)}&server=${map}`))

const delay = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms))

// ---------------------------------------------------------------------------
// 玩家自己的軌跡
// ---------------------------------------------------------------------------

/** 玩家自己車輛最近的歷史時刻，用來在資料中認出自己（selfOnPath）。 */
const ownPath: PathPoint[] = []

/** 間中記下玩家車輛的一個時刻，只保留最近 OWN_PATH_KEPT_MS 內的。 */
function recordOwnMoment() {
  const telemetry = useLive.getState().telemetry
  if (!telemetry) return
  const at = Date.now()
  const tail = ownPath.at(-1)
  if (tail && at - tail.at < OWN_PATH_SAMPLE_MS) return
  ownPath.push({ at, x: telemetry.x, z: telemetry.z, heading: telemetry.heading })
  while (ownPath.length && at - ownPath[0].at > OWN_PATH_KEPT_MS) ownPath.shift()
}

/** 玩家車輛現在的位置；沒有遙測時回傳 null。 */
function ownTruckNow(): { x: number; z: number } | null {
  const telemetry = useLive.getState().telemetry
  return telemetry ? { x: telemetry.x, z: telemetry.z } : null
}

/** 一批讀數中最新的定位時間（秒）；空批回傳 fallback。 */
function newestTimeOf(players: readonly FeedPlayer[], fallback: number): number {
  return players.reduce((latest, player) => Math.max(latest, player.time), players.length ? -Infinity : fallback)
}

// ---------------------------------------------------------------------------
// 跟隨主迴圈
// ---------------------------------------------------------------------------

/** 由現在起，在遊戲以 TruckersMP 運行期間讀取其他玩家。回傳停止跟隨的函數。 */
export function followTruckersMp(): () => void {
  let generation = 0
  const start = () => {
    const mine = ++generation
    void pollLoop(() => mine === generation)
  }
  const stop = () => {
    generation++
    useTruckersMp.setState(clearedSession())
  }
  if (useLive.getState().truckersmp) start()
  const unsubscribe = useLive.subscribe((live, before) => {
    if (live.truckersmp && live.telemetry !== before.telemetry) recordOwnMoment()
    // 換了 TruckersMP 下的遊戲（或終於知道是哪款）：伺服器重新找過。
    if (live.truckersmp === before.truckersmp && live.truckersmpGame === before.truckersmpGame) return
    if (live.truckersmp) start()
    else stop()
  })
  return () => {
    unsubscribe()
    stop()
  }
}

/** 先找出玩家所在伺服器，之後定期讀取畫面所需範圍，直至 going() 為假。 */
async function pollLoop(going: () => boolean) {
  let ownMisses = 0
  let tick = 0
  let lastSuccessfulRead = performance.now()
  const previousShown = new Map<number, OtherPlayer>()
  const previousAlong = new Map<number, OtherPlayer>()
  const previousAhead = new Map<number, OtherPlayer>()
  const remember = (store: Map<number, OtherPlayer>, players: OtherPlayer[]) => {
    store.clear()
    for (const player of players) store.set(player.id, player)
  }
  // SDK 報的伺服器及其地圖編號，上次推算的結果。
  let sdkNamedServer: { id: number; map: number } | null = null

  while (going()) {
    const { server, self, view, corridor, ahead } = useTruckersMp.getState()
    const truck = ownTruckNow()
    // SDK 報的玩家伺服器與編號（外掛有傳來時）。
    const sdk = useLive.getState().nearby
    try {
      // SDK 報的已是另一台伺服器：重新找過。
      if (sdk && server !== null && sdkNamedServer && sdkNamedServer.id !== sdk.server) {
        useTruckersMp.setState(clearedSession())
        continue
      }

      if (server === null) {
        let found: { server: number; self: number | null } | null = null
        let ambiguous = false
        const running = await listServers(useLive.getState().truckersmpGame)
        if (!going()) return
        // SDK 已指明伺服器：不必再找玩家自己的車。
        const namedMatch = sdk ? running.find((each) => each.id === sdk.server) : undefined
        if (sdk && namedMatch) {
          sdkNamedServer = namedMatch
          // 玩家編號用 SDK 的（剛加入時 SDK 可能未有：之後由每次讀數推算）。
          found = { server: namedMatch.map, self: sdk.local >= 0 ? sdk.local : null }
        } else if (truck && ownPath.length) {
          // 逐台伺服器找吻合玩家軌跡的車：只在一台上吻合，才是玩家所在的那台。
          sdkNamedServer = null
          const fits: { server: number; self: number }[] = []
          for (const { map } of running) {
            if (!going()) return
            const mine = selfOnPath(await fetchArea(map, around(truck, AROUND_OWN_TRUCK_M)), ownPath)
            if (mine) fits.push({ server: map, self: mine.player.id })
          }
          if (fits.length === 1) found = fits[0]
          ambiguous = fits.length > 1
        }
        if (!going()) return
        if (!found) {
          await delay(ambiguous ? AMBIGUOUS_RETRY_MS : SEARCH_RETRY_MS)
          continue
        }
        useTruckersMp.setState(found)
        ownMisses = 0
        continue
      }

      tick++

      // 顯示範圍連同玩家周邊一起讀（自己的車在周邊範圍內核實）；
      // 沒有畫面顯示時，只間中讀周邊。
      if (truck && (view || tick % SURROUNDINGS_POLL_EVERY === 0)) {
        const area = view ? boundingUnion(view, around(truck, AROUND_OWN_TRUCK_M)) : around(truck, AROUND_OWN_TRUCK_M)
        const shown = await fetchArea(server, area)
        if (!going()) return
        // 由今次讀數定出玩家自己的編號（重新加入時可能改變），並從其他車輛中剔除。
        const sdkOthers = sdk ? { local: sdk.local, others: sdk.players.map(([id]) => id) } : null
        const me = ownId(shown, truck, self, sdkOthers)
        if (me !== self) useTruckersMp.setState({ self: me })
        // 是否仍是玩家所在伺服器：SDK 指明是，或自己的車仍在軌跡吻合的位置
        // （認錯伺服器的話，自己的車很快便會對不上）。
        const mine = shown.find((player) => player.id === me)
        const stillOurs =
          sdkNamedServer !== null ||
          (mine !== undefined && (ownPath.length === 0 || pathDistance(mine, ownPath) !== null))
        ownMisses = stillOurs ? 0 : ownMisses + 1
        if (ownMisses >= OWN_TRUCK_MISS_LIMIT) {
          previousShown.clear()
          previousAlong.clear()
          previousAhead.clear()
          useTruckersMp.setState(clearedSession())
          continue
        }
        const known = useTruckersMp.getState()
        const newest = newestTimeOf(shown, known.newest)
        const readAt = performance.now()
        useTruckersMp.setState({
          newest,
          tracks: withRead(known.tracks, shown, me),
          clock: shown.length ? feedClock(known.clock, newest - readAt / 1000) : known.clock,
        })
        lastSuccessfulRead = performance.now()
      }

      if (corridor && tick % CORRIDOR_POLL_EVERY === 0) {
        const along = otherPlayers(await fetchArea(server, corridor), useTruckersMp.getState().self, previousAlong)
        if (!going()) return
        remember(previousAlong, along)
        // 仍是同一條供選擇路線才寫入（期間可能已改選另一條）。
        if (useTruckersMp.getState().corridor === corridor) useTruckersMp.setState({ along })
      } else if (!corridor && ahead && tick % CORRIDOR_POLL_EVERY === 0) {
        const aheadAlong = otherPlayers(await fetchArea(server, ahead), useTruckersMp.getState().self, previousAhead)
        if (!going()) return
        remember(previousAhead, aheadAlong)
        if (useTruckersMp.getState().ahead) useTruckersMp.setState({ aheadAlong })
      }
    } catch {
      // 資料來源暫時連不上：下次再試，期間沿用上次讀數一段時間。
      if (performance.now() - lastSuccessfulRead > STALE_READ_KEPT_MS) {
        previousShown.clear()
        useTruckersMp.setState({ tracks: new Map() })
      }
    }
    await delay(POLL_INTERVAL_MS)
  }
}
