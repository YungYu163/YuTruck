import type { Point } from './route'
import type { Area, OtherPlayer } from './truckersmpFeed'

/**
 * 路線沿途的交通狀況，來自 TruckersMP 的其他玩家：與路線同向的貨車
 * 擠在一起緩行的一段，畫成黃色（緩慢）或紅色（擠塞）。做法是把路線
 * 切成短段，每輛在路線上、同向行駛的貨車計入所在段；段內貨車夠多時，
 * 以速度中位數判定緩慢或擠塞（夾雜一兩輛停著的車不影響判定）。
 */

export type Jam = 'slow' | 'jammed'

/** 一段有交通狀況的路線：其折線與嚴重程度。 */
export interface TrafficStretch {
  line: Point[]
  level: Jam
}

/** 每段路線的長度（米）。 */
export const STRETCH = 200
/** 貨車離路線多遠（米）仍算在同一條路上（兩邊車道都計）。 */
export const ON_ROAD = 12
/** 與路線方向夾角在此範圍內（餘弦值）算同向。 */
const SAME_WAY = Math.cos(Math.PI / 3)
/** 一段要有多少輛貨車，交通判定才成立。 */
export const ENOUGH_TRUCKS = 3
/** 中位速度（米／秒）低於此為緩慢（50 km/h），再低為擠塞（20 km/h）。 */
export const SLOW_BELOW = 50 / 3.6
export const JAMMED_BELOW = 20 / 3.6

/** 路線折線（[x, z]，米）的涵蓋範圍，兩邊預留路面寬度；沒有折線為 `null`。
 * 交通資料只讀這個範圍內的貨車。 */
export function corridorOf(line: readonly Point[]): Area | null {
  if (line.length < 2) return null
  let minX = Infinity
  let maxX = -Infinity
  let minZ = Infinity
  let maxZ = -Infinity
  for (const [x, z] of line) {
    minX = Math.min(minX, x)
    maxX = Math.max(maxX, x)
    minZ = Math.min(minZ, z)
    maxZ = Math.max(maxZ, z)
  }
  return [minX - ON_ROAD, minZ - ON_ROAD, maxX + ON_ROAD, maxZ + ON_ROAD]
}

/** 貨車朝向的單位向量 [x, z]：資料來源的 heading 以弧度計，
 * 0 為北（−z），向西（−x）轉。 */
function facingOf(heading: number): Point {
  return [-Math.sin(heading), -Math.cos(heading)]
}

/** 折線每個頂點沿線的累計距離（米），與頂點一一對應。 */
function cumulativeDistances(line: readonly Point[]): number[] {
  const along = [0]
  for (let i = 1; i < line.length; i++) {
    const step = Math.hypot(line[i][0] - line[i - 1][0], line[i][1] - line[i - 1][1])
    along.push(along[i - 1] + step)
  }
  return along
}

/**
 * 貨車在路線上的沿線位置（米）：取離它最近、且與它同向的線段投影；
 * 不在路面上或不同向為 `null`。距離相同時以較後的線段為準。
 */
function positionOnRoute(line: readonly Point[], along: readonly number[], player: OtherPlayer): number | null {
  const [fx, fz] = facingOf(player.heading)
  let chosen: { distance: number; at: number } | null = null

  for (let i = 1; i < line.length; i++) {
    const [ax, az] = line[i - 1]
    const dx = line[i][0] - ax
    const dz = line[i][1] - az
    const segmentLength = Math.hypot(dx, dz)
    if (segmentLength === 0) continue

    // 投影比例夾在線段兩端之間。
    const t = Math.max(0, Math.min(1, ((player.x - ax) * dx + (player.z - az) * dz) / (segmentLength * segmentLength)))
    const distance = Math.hypot(player.x - (ax + dx * t), player.z - (az + dz * t))
    if (distance > ON_ROAD) continue
    if ((fx * dx + fz * dz) / segmentLength < SAME_WAY) continue

    if (chosen === null || distance <= chosen.distance) {
      chosen = { distance, at: along[i - 1] + segmentLength * t }
    }
  }
  return chosen?.at ?? null
}

/** 一組速度的中位數。 */
function medianOf(values: number[]): number {
  const sorted = [...values].sort((a, b) => a - b)
  const middle = sorted.length >> 1
  return sorted.length % 2 ? sorted[middle] : (sorted[middle - 1] + sorted[middle]) / 2
}

/** 一段的速度判定：貨車不足或行車暢順為 `null`。 */
function levelOf(speeds: number[]): Jam | null {
  if (speeds.length < ENOUGH_TRUCKS) return null
  const middle = medianOf(speeds)
  if (middle < JAMMED_BELOW) return 'jammed'
  return middle < SLOW_BELOW ? 'slow' : null
}

/** 折線沿線 `from` 至 `to`（米）之間的部分，端點內插、途經頂點保留。 */
function sliceLine(line: readonly Point[], along: readonly number[], from: number, to: number): Point[] {
  const pointAt = (distance: number): Point => {
    let i = 1
    while (i < line.length - 1 && along[i] < distance) i++
    const span = along[i] - along[i - 1]
    const t = span > 0 ? (distance - along[i - 1]) / span : 0
    return [line[i - 1][0] + (line[i][0] - line[i - 1][0]) * t, line[i - 1][1] + (line[i][1] - line[i - 1][1]) * t]
  }
  const points: Point[] = [pointAt(from)]
  for (let i = 0; i < line.length; i++) {
    if (along[i] > from && along[i] < to) points.push(line[i])
  }
  points.push(pointAt(to))
  return points
}

/** 折線 `line`（[x, z]，米）上有交通狀況的各段，依 `players`（有速度者）判定。 */
export function trafficAlong(line: readonly Point[], players: readonly OtherPlayer[]): TrafficStretch[] {
  if (line.length < 2) return []

  const along = cumulativeDistances(line)
  const length = along[along.length - 1]
  const stretchCount = Math.max(1, Math.ceil(length / STRETCH))
  const speedsByStretch: number[][] = Array.from({ length: stretchCount }, () => [])

  // 遠離整條路線的貨車先排除，不必逐段投影。
  const [minX, minZ, maxX, maxZ] = corridorOf(line) as Area
  for (const player of players) {
    if (player.speed === null) continue
    if (player.x < minX || player.x > maxX || player.z < minZ || player.z > maxZ) continue
    const at = positionOnRoute(line, along, player)
    if (at !== null) speedsByStretch[Math.min(stretchCount - 1, Math.floor(at / STRETCH))].push(player.speed)
  }

  const levels = speedsByStretch.map(levelOf)

  // 相鄰同級的段併成一條折線。
  const found: TrafficStretch[] = []
  let i = 0
  while (i < stretchCount) {
    const level = levels[i]
    if (!level) {
      i++
      continue
    }
    let end = i
    while (end + 1 < stretchCount && levels[end + 1] === level) end++
    found.push({
      line: sliceLine(line, along, i * STRETCH, Math.min(length, (end + 1) * STRETCH)),
      level,
    })
    i = end + 1
  }
  return found
}
