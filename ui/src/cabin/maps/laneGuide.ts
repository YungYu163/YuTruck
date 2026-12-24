/**
 * 行車線高亮幾何：把主機給的可用車道集合，變成地圖上的綠色帶。
 *
 * 主機（junctions.rs）按 prefab 車道可達性判定哪些入口車道能抵達
 * 路線出口（專用／共用），再與接近道路的車道中心配對；未證明的
 * 路段不給資料，本檔不猜車道。帶的中心線是路線 span 折線按偏差
 * 橫移（偏差相對路線已偏移位置，行駛方向右正），繪製時以螢幕
 * 寬度加粗成綠色光暈壓在藍線之下——真實車道寬在跟隨縮放下只有
 * 數像素，藍線本身已蓋過一條車道，照真寬畫等於看不見。
 */

import { offsetLine, type Point, type Spans } from './route'

/** 一條可用車道帶：中心偏差起訖（米）、首選、專用。 */
export interface LaneBand {
  fromDelta: number
  toDelta: number
  preferred: boolean
  dedicated: boolean
}

/** 一段路線的高亮：所在 span、所屬轉向 span、證據等級、可用帶。 */
export interface LaneGuide {
  span: number
  maneuverSpan: number
  proof: 'prefab' | 'matched'
  bands: LaneBand[]
}

/** 主機 routePaths 的 lanes 原始列：[span, 轉向 span, 證據, 帶列]。 */
export type LaneGuideRow = [
  span: number,
  maneuverSpan: number,
  proof: string,
  bands: [fromDelta: number, toDelta: number, preferred: boolean, dedicated: boolean][],
]

/** 接近段最多回溯的 span 數（與主機 GUIDE_APPROACH_SPANS 一致）。 */
export const LANE_GUIDE_APPROACH_SPANS = 8
/** 綠帶顯示距離上限（米）：轉向前 1200 米內才亮，首段再長也裁到此。 */
export const LANE_GUIDE_AHEAD_M = 1200
/** 帶偏差可信上限（米）：車道中心離路線偏移不可能超過此數。 */
const LANE_DELTA_MAX_M = 20
/** 一段最多帶數：再多是壞數據，不畫。 */
const LANE_BANDS_MAX = 8

/**
 * 解析主機 lanes 列；舊主機不送此欄位時回傳空（只用箭頭）。
 * 逐列驗證：span／轉向 span 為整數且距離合理（接近段不超過
 * 主機回溯上限、prefab 帶就在轉向 span、matched 帶在轉向前）、
 * 帶數有界、偏差有限且在可信範圍、旗標為真布林。壞列整列
 * 略去，不讓壞數據畫出假車道；重複列去重，結果按 span 排序。
 */
export function laneGuidesOf(rows: readonly LaneGuideRow[] | undefined): LaneGuide[] {
  if (!rows) return []
  const guides: LaneGuide[] = []
  const seen = new Set<string>()
  for (const row of rows) {
    if (!Array.isArray(row) || row.length !== 4) continue
    const [span, maneuverSpan, proof, bands] = row
    if (proof !== 'prefab' && proof !== 'matched') continue
    if (!Number.isInteger(span) || !Number.isInteger(maneuverSpan) || span < 0 || maneuverSpan < span) continue
    if (maneuverSpan - span > LANE_GUIDE_APPROACH_SPANS) continue
    if (proof === 'prefab' && span !== maneuverSpan) continue
    if (proof === 'matched' && span >= maneuverSpan) continue
    if (!Array.isArray(bands) || bands.length === 0 || bands.length > LANE_BANDS_MAX) continue
    const usable: LaneBand[] = []
    let valid = true
    for (const band of bands) {
      if (!Array.isArray(band) || band.length !== 4) {
        valid = false
        break
      }
      const [fromDelta, toDelta, preferred, dedicated] = band
      if (
        !Number.isFinite(fromDelta) ||
        !Number.isFinite(toDelta) ||
        Math.abs(fromDelta) > LANE_DELTA_MAX_M ||
        Math.abs(toDelta) > LANE_DELTA_MAX_M ||
        typeof preferred !== 'boolean' ||
        typeof dedicated !== 'boolean'
      ) {
        valid = false
        break
      }
      usable.push({ fromDelta, toDelta, preferred, dedicated })
    }
    if (!valid || usable.length === 0) continue
    const key = `${span}:${maneuverSpan}:${proof}`
    if (seen.has(key)) continue
    seen.add(key)
    guides.push({ span, maneuverSpan, proof, bands: usable })
  }
  return guides.sort((a, b) => a.span - b.span || a.maneuverSpan - b.maneuverSpan)
}

/**
 * 當前要顯示的一組高亮：以 guidance 下一個 maneuver 為上限——
 * 只亮該 maneuver 之前（含）最早一組，不提前亮下一組（圓環／
 * 掉頭／收費本身無 guide 時，其後的組要等駛過才亮）。無
 * guidance 上限（capSpan 為 null）時取最早未駛過的一組。
 * 已駛過的組不顯示；組別切換留一 span 遲滯（maneuverSpan 剛
 * 被 routeNext 越過時仍保留，避免在路口中閃切下一組）。
 */
export function activeLaneGuides(
  guides: readonly LaneGuide[],
  progressSpan: number,
  capSpan: number | null = null,
): LaneGuide[] {
  const eligible = guides.filter(
    (guide) => guide.maneuverSpan >= progressSpan && (capSpan === null || guide.maneuverSpan <= capSpan),
  )
  const next = eligible.map((guide) => guide.maneuverSpan).sort((a, b) => a - b)[0]
  if (next === undefined) return []
  return eligible.filter((guide) => guide.maneuverSpan === next && guide.span >= progressSpan - 1)
}

/**
 * 該轉向是否已有接近段配對高亮（箭頭退場的必要條件之一，實際
 * 退場還要看綠帶真可見，見 liveMap）：只有 prefab 內帶時箭頭
 * 保留作接近段引導；無高亮時箭頭照舊。
 */
export function laneGuideCoversApproach(guides: readonly LaneGuide[], maneuverNode: number): boolean {
  return guides.some(
    (guide) => guide.maneuverSpan === maneuverNode && guide.proof === 'matched' && guide.span < maneuverNode,
  )
}

/** 一條帶的中心線（地面座標）：span 折線按偏差橫移。 */
export function laneBandLine(spans: Spans, guide: LaneGuide, band: LaneBand): Point[] | null {
  const span = spans[guide.span]
  if (!span || span.length < 2) return null
  if (band.fromDelta === 0 && band.toDelta === 0) return span
  return offsetLine(span, band.fromDelta, band.toDelta)
}

/** 折線長度（地面米）。 */
export function polylineLength(line: readonly Point[]): number {
  let total = 0
  for (let i = 1; i < line.length; i++) {
    total += Math.hypot(line[i][0] - line[i - 1][0], line[i][1] - line[i - 1][1])
  }
  return total
}

/**
 * 裁剪折線：只留沿線距離 [fromM, toM] 之間的部分（插值補端點）。
 * 用於綠帶身後裁剪（fromM 為貨車位置）與首段 1200 米上限
 * （toM／fromM 按離轉向距離換算）。範圍外回傳空。
 */
export function cropPolyline(line: readonly Point[], fromM: number, toM: number): Point[] {
  if (line.length < 2 || toM <= fromM) return []
  const out: Point[] = []
  let along = 0
  for (let i = 1; i < line.length; i++) {
    const [ax, az] = line[i - 1]
    const [bx, bz] = line[i]
    const step = Math.hypot(bx - ax, bz - az)
    if (step === 0) continue
    const segFrom = Math.max(fromM, along)
    const segTo = Math.min(toM, along + step)
    if (segTo > segFrom) {
      const at = (distance: number): Point => {
        const t = (distance - along) / step
        return [ax + (bx - ax) * t, az + (bz - az) * t]
      }
      if (out.length === 0) out.push(at(segFrom))
      out.push(at(segTo))
    }
    along += step
    if (along >= toM) break
  }
  return out.length >= 2 ? out : []
}

/**
 * 點在折線上的沿線距離（最近投影）：綠帶身後裁剪以貨車位置
 * 換算。點離線太遠（>50 米）回傳 null，呼叫方不裁剪。
 */
export function alongPolyline(line: readonly Point[], point: Point): number | null {
  let along = 0
  let best: { distance: number; off: number } | null = null
  for (let i = 1; i < line.length; i++) {
    const [ax, az] = line[i - 1]
    const [bx, bz] = line[i]
    const dx = bx - ax
    const dz = bz - az
    const lengthSquared = dx * dx + dz * dz
    if (lengthSquared === 0) continue
    const length = Math.sqrt(lengthSquared)
    const t = Math.min(1, Math.max(0, ((point[0] - ax) * dx + (point[1] - az) * dz) / lengthSquared))
    const off = Math.hypot(ax + dx * t - point[0], az + dz * t - point[1])
    if (!best || off < best.off) best = { distance: along + length * t, off }
    along += length
  }
  return best && best.off <= 50 ? best.distance : null
}

/**
 * 疊包次序檢查（純判定，顯示在 store.ts）：地圖已被自檢查過
 * （紅綠燈包的 liveMap 在場）但行車線來源／圖層遲遲未出現，
 * 代表行車線包的 liveMap／style 被紅綠燈包覆蓋（疊錯次序），
 * 或圖層真缺失。地圖未建立（trafficSeenAt 為 null）不判定，
 * 免未開地圖便誤報；寬限期內不判定，免樣式載入中誤報。
 */
export function laneStackFault(state: {
  trafficSeenAt: number | null
  laneSeen: boolean
  now: number
  graceMs?: number
}): boolean {
  if (state.laneSeen || state.trafficSeenAt === null) return false
  return state.now - state.trafficSeenAt > (state.graceMs ?? 8000)
}
