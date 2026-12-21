import type { Destination, DestinationKind } from './places'
import { fromLngLat } from './projection'
import type { Point, Progress, Spans } from './route'

// 路線前方停靠點的篩選：行駛途中，地圖只推介餘下路線旁邊的地點，
// 絕不推介已經駛過的，並按沿路線的距離由近至遠排列。地點是否算數，
// 取決於它與未行路線的距離是否在該類別的容許範圍內——油站、休息區
// 就在路旁，貨場、經銷商則在路線經過的市鎮裏，範圍自然較寬。

/** 各類別地點與路線之間容許的最大距離（遊戲地面米數），按貼近道路的程度分組。 */
const REACH_GROUPS: ReadonlyArray<readonly [number, readonly DestinationKind[]]> = [
  // 就在路旁的設施。
  [1000, ['fuel', 'service', 'parking', 'hotel', 'weigh']],
  [2000, ['recruitment']],
  // 在路線經過的市鎮裏。
  [3000, ['garage', 'dealer', 'company', 'ferry', 'train']],
  [5000, ['city']],
]

export const REACH: Record<DestinationKind, number> = Object.fromEntries(
  REACH_GROUPS.flatMap(([metres, kinds]) => kinds.map((kind): [DestinationKind, number] => [kind, metres])),
) as Record<DestinationKind, number>

/** 路線前方的一個地點：沿路線距貨車多遠、偏離路線多遠，單位同為米。 */
export interface Ahead {
  place: Destination
  along: number
  off: number
}

/** 尚未行駛的路線：折線點、每點沿路線的累計距離，以及路段的格網索引。 */
interface RemainingRoute {
  points: Point[]
  /** 與 points 一一對應：由貨車位置起沿路線量度的距離。 */
  along: number[]
  /** 路段編號按其中點所在的格網格子分組，查詢時只看附近格子。 */
  cells: Map<string, number[]>
}

/** 格網格子的邊長（米）。找某地點附近的路段時，只需查看其容許範圍內的格子。 */
const CELL_SIZE = 1000

function cellKey(x: number, z: number): string {
  return `${Math.floor(x / CELL_SIZE)},${Math.floor(z / CELL_SIZE)}`
}

/**
 * 由貨車目前在路線上的位置（progress）起，截取餘下路線：
 * 先接上所在路段餘下的點，再逐段接上之後的路段（每段的首點與
 * 前段末點重合，故跳過），同時累計距離並建立格網索引。
 */
function remainingRoute(spans: Spans, progress: Progress): RemainingRoute {
  const points: Point[] = [progress.at]
  const currentSpan = spans[progress.span] ?? []
  points.push(...currentSpan.slice(progress.index + 1))
  for (const span of spans.slice(progress.span + 1)) {
    points.push(...span.slice(1))
  }

  const along: number[] = [0]
  const cells = new Map<string, number[]>()
  for (let i = 1; i < points.length; i++) {
    const [ax, az] = points[i - 1]
    const [bx, bz] = points[i]
    along.push(along[i - 1] + Math.hypot(bx - ax, bz - az))
    const key = cellKey((ax + bx) / 2, (az + bz) / 2)
    const bucket = cells.get(key)
    if (bucket) bucket.push(i - 1)
    else cells.set(key, [i - 1])
  }
  return { points, along, cells }
}

/**
 * 點 point 在單一路段 a→b 上的最近位置：回傳沿路線的距離與偏離距離。
 * 把 point 投影到路段方向上，投影比例夾在路段兩端之間。
 */
function nearestOnSegment(route: RemainingRoute, segment: number, point: Point): { along: number; off: number } {
  const [ax, az] = route.points[segment]
  const [bx, bz] = route.points[segment + 1]
  const dx = bx - ax
  const dz = bz - az
  const lengthSquared = dx * dx + dz * dz
  const projected = lengthSquared > 0 ? ((point[0] - ax) * dx + (point[1] - az) * dz) / lengthSquared : 0
  const t = Math.min(1, Math.max(0, projected))
  return {
    along: route.along[segment] + Math.sqrt(lengthSquared) * t,
    off: Math.hypot(ax + dx * t - point[0], az + dz * t - point[1]),
  }
}

/**
 * 在餘下路線中找最接近 point 的位置；偏離超過 reach 時視為不在路線旁，
 * 回傳 null。路段本身很短（數米），所以容許範圍內的路段，其中點必定
 * 落在 point 周圍 reach 再加一格的範圍內，只查這些格子便足夠。
 */
function nearestOnRoute(route: RemainingRoute, point: Point, reach: number): { along: number; off: number } | null {
  const ring = Math.ceil(reach / CELL_SIZE) + 1
  const centerCellX = Math.floor(point[0] / CELL_SIZE)
  const centerCellZ = Math.floor(point[1] / CELL_SIZE)
  let best: { along: number; off: number } | null = null
  for (let dx = -ring; dx <= ring; dx++) {
    for (let dz = -ring; dz <= ring; dz++) {
      const bucket = route.cells.get(`${centerCellX + dx},${centerCellZ + dz}`) ?? []
      for (const segment of bucket) {
        const candidate = nearestOnSegment(route, segment, point)
        if (candidate.off <= reach && (best === null || candidate.off < best.off)) {
          best = candidate
        }
      }
    }
  }
  return best
}

/**
 * 由 places 中挑出位於貨車前方、且在各自類別容許範圍內的停靠點，
 * 按沿路線距離由近至遠排列。貨車已經到達的地點（就在車旁）不算停靠點。
 */
export function placesAhead(places: readonly Destination[], spans: Spans, progress: Progress): Ahead[] {
  const route = remainingRoute(spans, progress)

  // 先以路線的外接範圍（向外擴最大容許距離）粗篩，範圍外的地點不必細查。
  // 路線點數可能很多，逐點掃描而非展開傳入 Math.min／max。
  const widestReach = Math.max(...Object.values(REACH))
  let minX = Infinity
  let maxX = -Infinity
  let minZ = Infinity
  let maxZ = -Infinity
  for (const [x, z] of route.points) {
    minX = Math.min(minX, x - widestReach)
    maxX = Math.max(maxX, x + widestReach)
    minZ = Math.min(minZ, z - widestReach)
    maxZ = Math.max(maxZ, z + widestReach)
  }

  const found: Ahead[] = []
  for (const place of places) {
    const point = fromLngLat(...place.at)
    if (point[0] < minX || point[0] > maxX || point[1] < minZ || point[1] > maxZ) continue
    const nearest = nearestOnRoute(route, point, REACH[place.kind])
    if (nearest !== null && nearest.along > 1) {
      found.push({ place, along: nearest.along, off: nearest.off })
    }
  }
  found.sort((a, b) => a.along - b.along)
  return found
}
