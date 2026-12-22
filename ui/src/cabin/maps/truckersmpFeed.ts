/**
 * TruckersMP 即時地圖資料的純處理層（輪詢與狀態在 truckersmp.ts）。
 *
 * 這裡只做四件事：把原始回應篩成需要的欄位、從一批讀數中認出玩家自己的車、
 * 由相鄰兩次讀數推算其他車輛的移動、以及保存每輛車最近幾個位置供地圖平滑繪製。
 * 座標一律用遊戲座標（x、z，單位米）；資料來源的 Y 即遊戲的 z。
 * 時間除特別註明外，都是資料來源自己的時鐘（秒）。
 */

// ---------------------------------------------------------------------------
// 型別
// ---------------------------------------------------------------------------

/** 其他玩家的車輛（已整理）：位置、朝向（弧度，資料來源原值）、移動向量與速率
 * （米／秒，由相鄰兩次讀數推算；未有兩次讀數前速率為 null）、最後被定位的時間。 */
export interface OtherPlayer {
  id: number
  x: number
  z: number
  heading: number
  vx: number
  vz: number
  speed: number | null
  time: number
}

/** 地圖上的一塊矩形範圍（遊戲 x、z，米）：西、北（z 較小）、東、南。 */
export type Area = [x0: number, z0: number, x1: number, z1: number]

/** 資料來源曾把一輛車放在哪裏、何時（秒，資料來源時鐘）。 */
export interface Sample {
  t: number
  x: number
  z: number
}

/** 一筆資料來源紀錄，只保留用得上的欄位。 */
export interface FeedPlayer {
  id: number
  x: number
  z: number
  heading: number
  time: number
}

/** 玩家自己車輛的一個歷史時刻，用來在資料中認出自己：時刻（頁面牆鐘，毫秒）、
 * 位置（遊戲 x、z）與朝向（圈數，0 為北，與遊戲一致）。 */
export interface PathPoint {
  at: number
  x: number
  z: number
  heading: number
}

// ---------------------------------------------------------------------------
// 常數
// ---------------------------------------------------------------------------

/** 每輛車保留的最近位置數目，足夠讓地圖延遲數秒在兩點之間平滑繪製。 */
export const TRACK_SAMPLES = 6

/** 資料中的車要離玩家多近（米）才可能當作玩家自己的車（資料比遊戲慢數秒）。 */
export const SELF_WITHIN = 150

/** 資料中的車要離玩家當時位置多近（米）、朝向多接近（圈數），才算玩家自己的車：
 * 另一伺服器上恰好停在旁邊的陌生人，兩者同時吻合的機會很低。 */
export const PATH_WITHIN = 30
const HEADING_TOLERANCE_TURNS = 30 / 360

/** 比最新一筆舊這麼多秒以上的車視為已離開（離開伺服器或不再被追蹤）。 */
const STALE_LIMIT_S = 30

/** 資料時鐘與頁面時鐘容許相差的秒數：只比對這段時間內的歷史時刻。 */
const CLOCK_SLACK_S = 4

// ---------------------------------------------------------------------------
// 小工具
// ---------------------------------------------------------------------------

/** 一批讀數中最新的定位時間；空批為 -Infinity（呼叫端據此自然篩走全部）。 */
function latestTimeOf(players: readonly FeedPlayer[]): number {
  return players.reduce((latest, player) => Math.max(latest, player.time), -Infinity)
}

/** 兩個朝向（圈數）之間較小的夾角，結果在 0 至 0.5 之間。 */
function headingGapTurns(a: number, b: number): number {
  const apart = Math.abs(a - b) % 1
  return Math.min(apart, 1 - apart)
}

function isUsableNumber(value: unknown): value is number {
  return typeof value === 'number' && Number.isFinite(value)
}

// ---------------------------------------------------------------------------
// 範圍與查詢字串
// ---------------------------------------------------------------------------

/** 以一點為中心、四邊各伸出 metres 米的正方形範圍。 */
export function around(point: { x: number; z: number }, metres: number): Area {
  return [point.x - metres, point.z - metres, point.x + metres, point.z + metres]
}

/** 把範圍寫成資料來源要求的查詢字串：x1、y1 為左上角（其 y 即遊戲 z，y1 較大），
 * x2、y2 為右下角，全部取整米。 */
export function areaQuery([x0, z0, x1, z1]: Area): string {
  const whole = (value: number) => Math.round(value)
  return `x1=${whole(x0)}&y1=${whole(z1)}&x2=${whole(x1)}&y2=${whole(z0)}`
}

// ---------------------------------------------------------------------------
// 原始回應整理
// ---------------------------------------------------------------------------

/** 從資料來源的回應中，只取格式完整的紀錄與需要的欄位；其餘一概丟棄。 */
export function readFeed(answer: unknown): FeedPlayer[] {
  const rows = (answer as { Data?: unknown } | null)?.Data
  if (!Array.isArray(rows)) return []
  const players: FeedPlayer[] = []
  for (const row of rows) {
    const { X, Y, Heading, PlayerId, Time } = (row ?? {}) as Record<string, unknown>
    if ([X, Y, Heading, PlayerId, Time].every(isUsableNumber)) {
      players.push({
        id: PlayerId as number,
        x: X as number,
        z: Y as number,
        heading: Heading as number,
        time: Time as number,
      })
    }
  }
  return players
}

// ---------------------------------------------------------------------------
// 軌跡：保存與插值
// ---------------------------------------------------------------------------

/**
 * 把一次讀數併入各車的最近位置（舊至新排列）：玩家自己的車不收，
 * 資料已停止定位的車不收；不在今次讀數中的車（離開範圍或已消失）直接丟棄；
 * 資料未有更新的車，其位置串原樣保留。
 */
export function withRead(
  tracks: ReadonlyMap<number, readonly Sample[]>,
  read: readonly FeedPlayer[],
  self: number | null,
): Map<number, Sample[]> {
  const newest = latestTimeOf(read)
  const merged = new Map<number, Sample[]>()
  for (const player of read) {
    if (player.id === self || newest - player.time > STALE_LIMIT_S) continue
    const previous = tracks.get(player.id) ?? []
    const tail = previous.at(-1)
    merged.set(
      player.id,
      tail && tail.t >= player.time
        ? [...previous]
        : [...previous, { t: player.time, x: player.x, z: player.z }].slice(-TRACK_SAMPLES),
    )
  }
  return merged
}

/** 一輛車在時刻 t（資料時鐘）的位置，在已知位置之間直線插值：
 * 早於第一點就停在第一點，晚於最後一點就停在最後一點（等下一次讀數，不自行駛前）。 */
export function trackAt(samples: readonly Sample[], t: number): [x: number, z: number] {
  const first = samples[0]
  if (t <= first.t) return [first.x, first.z]
  for (let i = 1; i < samples.length; i++) {
    const [a, b] = [samples[i - 1], samples[i]]
    if (t <= b.t) {
      const k = (t - a.t) / (b.t - a.t)
      return [a.x + (b.x - a.x) * k, a.z + (b.z - a.z) * k]
    }
  }
  const last = samples[samples.length - 1]
  return [last.x, last.z]
}

/** 估計資料時鐘與頁面時鐘的差距（秒），並保持平穩：每次量度只把估計輕輕拉過去，
 * 但相差超過數秒時直接跳過去（未有估計，或資料時鐘已重置）。
 * 資料時間只到整秒，單次量度本身可差至一秒。 */
export function feedClock(known: number | null, measured: number): number {
  if (known === null || Math.abs(measured - known) > 5) return measured
  return known + (measured - known) * 0.1
}

// ---------------------------------------------------------------------------
// 認出玩家自己的車
// ---------------------------------------------------------------------------

/** 資料中離玩家車輛最近的一輛，前提是距離不超過 within（米）。 */
export function findSelf(
  players: readonly FeedPlayer[],
  truck: { x: number; z: number },
  within = SELF_WITHIN,
): FeedPlayer | null {
  let nearest: FeedPlayer | null = null
  let nearestDistance = within
  for (const player of players) {
    const distance = Math.hypot(player.x - truck.x, player.z - truck.z)
    if (distance <= nearestDistance) {
      nearest = player
      nearestDistance = distance
    }
  }
  return nearest
}

/** 資料中一輛車離「玩家當時所在位置」的距離（米），前提是時刻接近且朝向相同；
 * 不吻合回傳 null。資料的朝向是遊戲朝向的弧度值。 */
export function pathDistance(player: FeedPlayer, path: readonly PathPoint[]): number | null {
  const placedAtMs = player.time * 1000
  const headingTurns = player.heading / (2 * Math.PI)
  let closest: number | null = null
  for (const moment of path) {
    if (
      Math.abs(moment.at - placedAtMs) > CLOCK_SLACK_S * 1000 ||
      headingGapTurns(moment.heading, headingTurns) > HEADING_TOLERANCE_TURNS
    ) {
      continue
    }
    const distance = Math.hypot(moment.x - player.x, moment.z - player.z)
    if (distance <= PATH_WITHIN && (closest === null || distance < closest)) closest = distance
  }
  return closest
}

/** 以歷史軌跡在一次讀數中認出玩家自己的車：吻合者之中距離最短的一輛。 */
export function selfOnPath(
  players: readonly FeedPlayer[],
  path: readonly PathPoint[],
): { player: FeedPlayer; distance: number } | null {
  let winner: { player: FeedPlayer; distance: number } | null = null
  for (const player of players) {
    const distance = pathDistance(player, path)
    if (distance !== null && (winner === null || distance < winner.distance)) {
      winner = { player, distance }
    }
  }
  return winner
}

/**
 * 由一次讀數定出玩家在資料中的編號（有 TruckersMP SDK 資訊時）：
 * SDK 說的編號若在讀數中出現就用它；否則找離玩家車輛最近、又不是 SDK 已知
 * 其他玩家的車（其餘車輛都由 SDK 繪製）；再不行就用 SDK 的編號或先前已知的。
 * 沒有 SDK 時一律沿用先前已知的編號。
 */
export function ownId(
  read: readonly FeedPlayer[],
  truck: { x: number; z: number } | null,
  known: number | null,
  sdk: { local: number; others: readonly number[] } | null,
): number | null {
  if (!sdk) return known
  const fromSdk = sdk.local >= 0 ? sdk.local : null
  if (fromSdk !== null && read.some((player) => player.id === fromSdk)) return fromSdk
  if (truck) {
    const knownOthers = new Set(sdk.others)
    const candidate = findSelf(
      read.filter((player) => !knownOthers.has(player.id)),
      truck,
      SELF_WITHIN * 3,
    )
    if (candidate) return candidate.id
  }
  return fromSdk ?? known
}

// ---------------------------------------------------------------------------
// 其他車輛與其移動
// ---------------------------------------------------------------------------

/** 一次讀數中的其他玩家（剔除自己與已停止定位者），每輛附上由上次讀數推算的移動；
 * 資料未有更新的車，移動沿用上次的數值。 */
export function otherPlayers(
  read: readonly FeedPlayer[],
  self: number | null,
  before: ReadonlyMap<number, OtherPlayer>,
): OtherPlayer[] {
  const newest = latestTimeOf(read)
  return read
    .filter((player) => player.id !== self && newest - player.time <= STALE_LIMIT_S)
    .map((player) => {
      const previous = before.get(player.id)
      const elapsed = previous ? player.time - previous.time : 0
      // 位置有更新：以兩次讀數之差算移動；否則沿用舊值。
      if (previous && elapsed > 0) {
        const [vx, vz] = [(player.x - previous.x) / elapsed, (player.z - previous.z) / elapsed]
        return { ...player, vx, vz, speed: Math.hypot(vx, vz) }
      }
      return { ...player, vx: previous?.vx ?? 0, vz: previous?.vz ?? 0, speed: previous?.speed ?? null }
    })
}
