import { useEffect, useState } from 'react'
import { onMapChange, useMapData } from './mapData'
import { fromLngLat } from './projection'
import type { Point, Progress, Spans } from './route'
import { expectedLaneOffsetSign, inferDrivingSide, type DrivingSide } from './trafficRules'

/**
 * 紅綠燈位置（地圖匯出的 `trafficLights` 檔案）：每處是燈柱位置、
 * 受該燈管車道的停車線與行車方向，同一路口每個接近方向各一處。
 * 只做位置與沿路線距離，不顯示即時燈色、不做倒數——遙測沒有燈色，
 * 相位亦未驗證，不假造。
 */

export interface TrafficLight {
  /** 經度、緯度（燈柱處，地圖圖標位置） */
  at: [number, number]
  /** 行車方向（地面座標單位向量，x 向東、z 向南） */
  dir: [number, number]
  /** 停車線經度、緯度（沿路線距離以此量度，不用燈柱位置：
   * 燈柱可能在路口對面，拿它量距離會多算一截路口寬度）。 */
  stop?: [number, number]
  /** 受管車道本身的方向（地面座標單位向量，builder 60 起）：號誌所掛
   * 導航曲線的精確方向，聚合不平均。順逆判定以此為準；舊數據沒有
   * 此欄時退回 `dir`（聚合平均方向）。 */
  laneDir?: [number, number]
  /** 停車線相對入口節點線（道路中心近似）的橫向偏移（米，沿 laneDir
   * 右方為正，builder 60 起）：靠右行駛為正、英國靠左為負，符號即
   * 行車側。量不到（路口內部曲線）為 null 或缺欄，偏移守衛不啟動。
   * 車道索引數據層拿不到，故只有方向向量加偏移，沒有索引。 */
  laneOffset?: number | null
}

const finitePair = (value: unknown): value is [number, number] =>
  Array.isArray(value) && value.length === 2 && value.every((each) => Number.isFinite(each))

function isUsableLight(light: TrafficLight | null): light is TrafficLight {
  if (!light || !finitePair(light.at) || !finitePair(light.dir)) return false
  // 方向須為單位向量量級：零向量或異常值分不了方向，寧可不用。
  const length = Math.hypot(light.dir[0], light.dir[1])
  return length > 0.5 && length < 1.5 && (light.stop === undefined || finitePair(light.stop))
}

// 每個檔案只載入一次，key 為檔案位址（與 places.ts 同一做法）。
const loading = new Map<string, Promise<TrafficLight[] | null>>()

async function fetchLights(url: string): Promise<TrafficLight[] | null> {
  try {
    const response = await fetch(url, { signal: AbortSignal.timeout(15_000) })
    if (!response.ok) return null
    const data: unknown = await response.json()
    if (Array.isArray(data)) return (data as TrafficLight[]).filter(isUsableLight)
    // builder 52 起 traffic-lights.json 為 GeoJSON FeatureCollection，
    // 供地圖圖層直供；膠囊由此還原位置與方向。
    const features = (data as { features?: unknown })?.features
    if (!Array.isArray(features)) return null
    return features
      .map((feature) => {
        const f = feature as {
          geometry?: { type?: unknown; coordinates?: unknown }
          properties?: { kind?: unknown; dir?: unknown; stop?: unknown; laneDir?: unknown; laneOffset?: unknown }
        }
        if (f.geometry?.type !== 'Point' || f.properties?.kind === 'speed-camera') return null
        return {
          at: f.geometry?.coordinates,
          dir: f.properties?.dir,
          stop: f.properties?.stop,
          laneDir: f.properties?.laneDir,
          laneOffset: f.properties?.laneOffset,
        } as TrafficLight
      })
      .filter(isUsableLight)
  } catch {
    return null
  }
}

/** 載入紅綠燈位置（liveMap 沿途顯示與 hook 共用同一快取）。 */
export function loadTrafficLights(url: string): Promise<TrafficLight[] | null> {
  const cached = loading.get(url)
  if (cached) return cached
  const pending = fetchLights(url)
  loading.set(url, pending)
  void pending.then((data) => {
    if (data === null && loading.get(url) === pending) loading.delete(url)
  })
  return pending
}

/** 目前地圖的紅綠燈位置：`null` 為沒有（舊地圖未匯出），`undefined` 為載入中。 */
export function useTrafficLights(): TrafficLight[] | null | undefined {
  const map = useMapData()
  const url = map?.trafficLights ?? null
  const [loaded, setLoaded] = useState<{ url: string; lights: TrafficLight[] | null } | null>(null)
  const [attempt, setAttempt] = useState(0)
  useEffect(
    () =>
      onMapChange(() => {
        if (loaded?.url === url && loaded.lights === null) setAttempt((count) => count + 1)
      }),
    [loaded, url],
  )
  useEffect(() => {
    if (!url) return
    let current = true
    loadTrafficLights(url).then((lights) => current && setLoaded({ url, lights }))
    return () => {
      current = false
    }
  }, [url, attempt])
  if (map === undefined) return undefined
  if (!url) return null
  return loaded?.url === url ? loaded.lights : undefined
}

/** 沿路線前方多遠（地面米）開始算下一個紅綠燈；膠囊顯示範圍由呼叫方再收窄。 */
export const TRAFFIC_LIGHT_AHEAD_M = 400
/** 燈與路線容許的偏離（地面米）：停車線就在車道上，10 米已給足車道寬
 * 與轉彎車道偏移；再寬會把平行街道同向的燈誤認成本路的燈。 */
const OFF_ROUTE_M = 10
/** 方向點積下限：只認與行車方向大致同向的燈，對向與橫向不算。 */
const SAME_WAY_DOT = 0.7
/** 偏移守衛的對向側距離下限（米）：逾一條車道寬（4.5 米）加餘量，
 * 相鄰同向車道的停車線（橫向約 4.5 米）不被誤殺。 */
const ONCOMING_LATERAL_M = 7
/** 偏移守衛只在點積未強同向時啟動：強同向（直行同向車道）真燈不可
 * 漏，多車道最外側停車線橫向再遠亦保留；守衛針對的是點積勉強
 * 合格（斜交路段把對向燈救回）而停車線遠落對向側者。 */
const ONCOMING_GUARD_DOT = 0.95

/** 順逆判定用的有效方向：laneDir（精確車道方向）優先，缺欄或異常
 * （舊數據）退回 dir（聚合平均）。回傳正規化向量。 */
function laneDirectionOf(light: TrafficLight): [number, number] {
  const lane = light.laneDir
  if (finitePair(lane)) {
    const length = Math.hypot(lane[0], lane[1])
    if (length > 0.5 && length < 1.5) return [lane[0] / length, lane[1] / length]
  }
  return light.dir
}

/**
 * 停車線是否遠落在對向車道一側（偏移守衛）：laneOffset 符號即行車
 * 側（靠右正、英國靠左負），對向車行道在行車側的反面——靠右地區
 * 對向停車線在路線左邊（signedLateral 為負）、英國在右邊（為正），
 * 即 signedLateral 與 laneOffset 異號且距離逾 ONCOMING_LATERAL_M。
 * laneOffset 缺欄／近零（中心線上，符號無意義）／過大（分隔道路，
 * 同向車道本身可遠離路線）時不啟動，寧可保留不誤殺真燈。
 */
function onOncomingSide(light: TrafficLight, signedLateral: number, side: DrivingSide | null): boolean {
  const offset = light.laneOffset
  if (typeof offset !== 'number' || !Number.isFinite(offset)) return false
  if (Math.abs(offset) < 1 || Math.abs(offset) > 6) return false
  // 規則校準：已知地區行駛側時以規則預期符號為準，單顆偏移符號
  // 異常（mirrored 模板）不翻轉判定；未知退回逐顆符號。
  const sign = side ? expectedLaneOffsetSign(side) : Math.sign(offset)
  return signedLateral * sign < -ONCOMING_LATERAL_M
}


/**
 * 所在地區行駛側：只以貨車附近燈的 laneOffset 符號推斷。
 * 舊做法用全圖所有燈多數符號——歐洲大陸燈數遠多於英國，
 * 在英國永遠推斷成靠右，測速路側守衛與紅綠燈偏移守衛
 * 符號全反，順向相機被誤殺、對向燈被放行（Yu 英國實機）。
 * 先取 6 公里內燈，不足再擴至 20 公里；仍不足回 null，
 * 呼叫方退回逐顆符號／預設靠右。
 */
function localDrivingSide(lights: readonly TrafficLight[], at: Point): DrivingSide | null {
  // 英國／愛爾蘭座標區保底（Yu 2026-12-26 劍橋 A14 實機：順向3
  // 逆向剔0，鄉郊高速附近燈樣本不足／比例未達門檻令推斷回 null，
  // 未知保留把對向相機全放行）。ETS2 地面座標英倫三島範圍：
  // x -60000..-18000、z -32000..-11500（法國北部 z 較大，不入區）。
  // 區內靠左為交通法規事實，優先於燈樣本推斷。
  if (at[0] >= -60000 && at[0] <= -18000 && at[1] >= -32000 && at[1] <= -11500) return 'left'
  for (const radius of [6000, 20000, 50000]) {
    const offsets: (number | null | undefined)[] = []
    for (const light of lights) {
      if (typeof light.laneOffset !== 'number') continue
      const point = fromLngLat(...(light.stop ?? light.at))
      if (Math.abs(point[0] - at[0]) > radius || Math.abs(point[1] - at[1]) > radius) continue
      if (Math.hypot(point[0] - at[0], point[1] - at[1]) <= radius) offsets.push(light.laneOffset)
    }
    const side = inferDrivingSide(offsets)
    if (side) return side
  }
  return null
}

/** 餘下路線折線與逐點沿路線距離，截到前方 aheadM 為止。 */
function remainingRoute(
  spans: Spans,
  progress: Progress,
  aheadM: number,
  behindM = 0,
): { points: Point[]; along: number[] } {
  // 後方段（測速捲出屏幕用，Yu 2026-12-26）：由貨車位置沿已駛
  // 路線往回取 behindM，along 為負；圖標留在相機真位置相對後移，
  // 不 clamp 到貨車。紅綠燈不傳 behindM，行為不變。
  const backPoints: Point[] = []
  const backAlong: number[] = []
  if (behindM > 0) {
    let last: Point = progress.at
    let used = 0
    const walk: Point[] = []
    const currentSpan = spans[progress.span] ?? []
    for (let i = Math.min(progress.index, currentSpan.length - 1); i >= 0; i--) walk.push(currentSpan[i])
    for (let sIdx = progress.span - 1; sIdx >= 0; sIdx--) {
      const span = spans[sIdx]
      for (let i = span.length - 1; i >= 0; i--) walk.push(span[i])
    }
    for (const point of walk) {
      const step = Math.hypot(point[0] - last[0], point[1] - last[1])
      if (step === 0) continue
      if (used >= behindM) break
      if (used + step > behindM) {
        const t = (behindM - used) / step
        backPoints.push([last[0] + (point[0] - last[0]) * t, last[1] + (point[1] - last[1]) * t])
        backAlong.push(-behindM)
        break
      }
      backPoints.push(point)
      used += step
      backAlong.push(-used)
      last = point
    }
    backPoints.reverse(); backAlong.reverse()
  }
  const points: Point[] = [...backPoints, progress.at]
  const along: number[] = [...backAlong, 0]
  const push = (point: Point): boolean => {
    const last = points[points.length - 1]
    const step = Math.hypot(point[0] - last[0], point[1] - last[1])
    const used = along[along.length - 1]
    if (used + step > aheadM) {
      // 長路段跨過截斷點：插值補上截斷點本身，不整段丟棄——否則
      // 高速長 span 上範圍內的燈會整顆消失，標記忽有忽無。
      if (step > 0 && used < aheadM) {
        const t = (aheadM - used) / step
        points.push([last[0] + (point[0] - last[0]) * t, last[1] + (point[1] - last[1]) * t])
        along.push(aheadM)
      }
      return false
    }
    points.push(point)
    along.push(used + step)
    return true
  }
  let done = false
  const current = spans[progress.span] ?? []
  for (const point of current.slice(progress.index + 1)) {
    if (!push(point)) { done = true; break }
  }
  if (!done) {
    for (const span of spans.slice(progress.span + 1)) {
      for (const point of span.slice(1)) {
        if (!push(point)) { done = true; break }
      }
      if (done) break
    }
  }
  return { points, along }
}

/** 一顆沿途紅綠燈：投影到路線上的位置、沿路線距離與該處行車方向。 */
export interface RouteTrafficLight {
  /** 停車線投影到藍色路線上的地面座標（標記釘在此處）。 */
  at: Point
  /** 沿路線距貨車多遠（地面米）。 */
  distance: number
  /** 該處路線方向（單位向量，x 向東、z 向南），引線側向由此定。 */
  dir: [number, number]
  /** 燈的穩定身份（停車線座標）。 */
  id: string
}

/**
 * 路線前方紅綠燈（高德式沿途顯示，Yu 2026-12-24 拍板）：只認同向、
 * 停車線偏離路線不逾 OFF_ROUTE_M 的燈，投影點釘在路線上——不畫
 * 全圖燈柱位置，膠囊不再浮在路口中央。同一路口多方向只留最近一顆
 * （距離相差 25 米內視為同一路口），按距離排序取前 max 顆。
 */
export function routeTrafficLights(
  lights: readonly TrafficLight[],
  spans: Spans,
  progress: Progress,
  max = 3,
  aheadM = 1500,
): RouteTrafficLight[] {
  const { points, along } = remainingRoute(spans, progress, aheadM)
  // 交通規則校準：以貨車附近燈偏移符號推斷所在地區行駛側（靠左英國/愛爾蘭、
  // 其餘靠右），偏移守衛符號以規則為準；推斷不到退回現行邏輯。
  const drivingSide = localDrivingSide(lights, progress.at)
  if (points.length < 2) return []
  const [truckX, truckZ] = progress.at
  const found: RouteTrafficLight[] = []
  for (const light of lights) {
    const laneDir = laneDirectionOf(light)
    const point = fromLngLat(...(light.stop ?? light.at))
    if (Math.abs(point[0] - truckX) > aheadM + OFF_ROUTE_M) continue
    if (Math.abs(point[1] - truckZ) > aheadM + OFF_ROUTE_M) continue
    // 先定停車線真正所屬的路線段（橫向距離最近者），再只對該段驗
    // 同向。舊做法逐段驗同向、取沿路線最近的合格段：逆向燈在本段
    // 被拒後，可被前方彎道／折返／平行路段「救回」——該段方向恰與
    // 逆向燈同向、投影又在 10 米內，於是逆向燈漏入顯示（Yu 實機）。
    let nearest: {
      lateral: number
      signedLateral: number
      candidate: RouteTrafficLight
      dot: number
    } | null = null
    // 歸屬歧義守衛：另有路線段以相近橫向距離貼住停車線、而燈與該段
    // 逆向者，燈屬對向車道（左轉路口逆向燈停車線投影落入轉彎後段，
    // Yu 2026-12-24 實機），整顆排除，不讓轉彎後段救回。
    let oppositeLateral = Infinity
    for (let i = 1; i < points.length; i++) {
      const [ax, az] = points[i - 1]
      const [bx, bz] = points[i]
      const dx = bx - ax
      const dz = bz - az
      const lengthSquared = dx * dx + dz * dz
      if (lengthSquared === 0) continue
      const length = Math.sqrt(lengthSquared)
      const t = ((point[0] - ax) * dx + (point[1] - az) * dz) / lengthSquared
      if (t < 0 || t > 1) continue
      const projected: Point = [ax + dx * t, az + dz * t]
      const lateral = Math.hypot(projected[0] - point[0], projected[1] - point[1])
      if (lateral > OFF_ROUTE_M) continue
      const distance = along[i - 1] + length * t
      const segmentDot = (laneDir[0] * dx + laneDir[1] * dz) / length
      if (segmentDot < -SAME_WAY_DOT && lateral < oppositeLateral) oppositeLateral = lateral
      // 橫向最近者勝；近乎等距（平行折返兩段夾住停車線）取沿路線
      // 較近的一段，即貨車先到達的那段，不讓後段救回逆向燈。
      if (
        !nearest ||
        lateral < nearest.lateral - 1 ||
        (lateral <= nearest.lateral + 1 && distance < nearest.candidate.distance)
      ) {
        nearest = {
          lateral,
          // 停車線在路線段右邊為正（x 東、z 南，右向量 [-dz, dx]），
          // 與數據層 laneOffset 同一符號約定，偏移守衛據此分對向側。
          signedLateral: ((point[0] - projected[0]) * -dz + (point[1] - projected[1]) * dx) / length,
          candidate: { at: projected, distance, dir: [dx / length, dz / length], id: lightId(light) },
          dot: segmentDot,
        }
      }
    }
    if (
      nearest &&
      nearest.dot > SAME_WAY_DOT &&
      oppositeLateral > nearest.lateral + 3 &&
      // 車道綁定偏移守衛：點積勉強合格而停車線遠落對向側者，是對向
      // 車道的燈被斜交路段救回，排除；強同向真燈不啟動（見常數註）。
      !(nearest.dot < ONCOMING_GUARD_DOT && onOncomingSide(light, nearest.signedLateral, drivingSide))
    )
      found.push(nearest.candidate)
  }
  found.sort((a, b) => a.distance - b.distance)
  const kept: RouteTrafficLight[] = []
  for (const light of found) {
    if (kept.some((each) => Math.abs(each.distance - light.distance) < 25)) continue
    kept.push(light)
    if (kept.length >= max) break
  }
  return kept
}

/**
 * 沿途紅綠燈顯示穩定器（Yu 2026-12-25 實機：有時順向、有時全無、
 * 有時順逆同步，顯示很不穩定）。
 *
 * 不穩定來源在顯示層硬門檻逐次重算：進度逐幀由 progressOf 重新
 * 吸附，路口／平行車道附近 span 與 index 可跳變；routeTrafficLights
 * 的橫向 10 米、同向點積 0.7、歧義守衛 +3 米、25 米同路口合併全是
 * 硬門檻，進度抖一抖，同一顆燈便忽入忽出；進度或路線一幀為 null
 * 時 liveMap 更直接清空來源。數據本身不變，閃爍全來自逐次判定。
 *
 * 穩定器以遲滯吸收抖動，兩條規則：
 * 1. 新燈須連續出現 CONFIRM 次重算才顯示——單幀誤入（逆向救回、
 *    進度跳段）不閃現；真燈持續存在，延遲約一個重算週期。
 * 2. 已顯示的燈暫時消失時保留 HOLD_MS——進度跳變／一幀 null 不
 *    清空；已駛近停車線（PASS_M 內）消失視為已駛過，立即移除，
 *    不把駛過的燈留住。持續消失逾 HOLD_MS 才真正移除。
 */
export const ROUTE_LIGHT_CONFIRM_TICKS = 2
export const ROUTE_LIGHT_HOLD_MS = 1500
const ROUTE_LIGHT_PASS_M = 15

export interface RouteLightStability {
  /** 已確認顯示的燈：身份 → 燈與最後一次算到的時刻。 */
  shown: Map<string, { light: RouteTrafficLight; seenAt: number }>
  /** 待確認的新燈：身份 → 連續出現次數與最近一次的燈。 */
  pending: Map<string, { light: RouteTrafficLight; ticks: number }>
}

export function newRouteLightStability(): RouteLightStability {
  return { shown: new Map(), pending: new Map() }
}

/**
 * 餵入一次重算結果，回傳穩定後應顯示的燈（按距離排序、最多 max 顆）。
 * `now` 為毫秒時鐘（liveMap 的幀時間）；同一時刻重複餵入不重複計數
 * 由呼叫方節流保證（200ms 重算一次）。
 */
export function stabilizeRouteLights(
  state: RouteLightStability,
  computed: readonly RouteTrafficLight[],
  now: number,
  max = 3,
): RouteTrafficLight[] {
  const present = new Set(computed.map((light) => light.id))
  for (const light of computed) {
    const held = state.shown.get(light.id)
    if (held) {
      held.light = light
      held.seenAt = now
      state.pending.delete(light.id)
      continue
    }
    const waiting = state.pending.get(light.id)
    const ticks = (waiting?.ticks ?? 0) + 1
    if (ticks >= ROUTE_LIGHT_CONFIRM_TICKS) {
      state.shown.set(light.id, { light, seenAt: now })
      state.pending.delete(light.id)
    } else {
      state.pending.set(light.id, { light, ticks })
    }
  }
  // 待確認者今次缺席：連續計數歸零，單幀誤入永不顯示。
  for (const id of [...state.pending.keys()]) {
    if (!present.has(id)) state.pending.delete(id)
  }
  // 已顯示者缺席：保留 HOLD_MS 吸收抖動；已駛近停車線者立即移除。
  for (const [id, held] of [...state.shown]) {
    if (present.has(id)) continue
    if (held.light.distance <= ROUTE_LIGHT_PASS_M || now - held.seenAt > ROUTE_LIGHT_HOLD_MS) {
      state.shown.delete(id)
    }
  }
  return [...state.shown.values()]
    .map((held) => held.light)
    .sort((a, b) => a.distance - b.distance)
    .slice(0, max)
}

/** 路線取消／換路線時清空穩定狀態，不把舊路線的燈留到新路線。 */
export function resetRouteLightStability(state: RouteLightStability): void {
  state.shown.clear()
  state.pending.clear()
}

/**
 * 路線前方下一個紅綠燈距貨車多遠（沿路線地面米），沒有回 `null`。
 * 右側距離膠囊用；與沿途標記同一投影邏輯，範圍收窄至 400 米。
 */
export function nextTrafficLight(
  lights: readonly TrafficLight[],
  spans: Spans,
  progress: Progress,
): number | null {
  const { points } = remainingRoute(spans, progress, TRAFFIC_LIGHT_AHEAD_M)
  if (points.length < 2) return null
  const [nearestLight] = routeTrafficLights(lights, spans, progress, 1, TRAFFIC_LIGHT_AHEAD_M)
  const nearest = nearestLight?.distance ?? null
  const nearestId = nearestLight?.id ?? null
  // 停車線遲滯：已到達（12 米內）的燈記住身份，駛過停車線後仍
  // 保留至離開路口（身後 30 米）才切下一顆，不在停車線前後跳變。
  // 呼叫方只收距離、簽名不變，遲滯狀態留在本模組。
  if (nearest !== null && nearest <= ARRIVED_M && nearestId) {
    arrivedLight = { id: nearestId, stop: stopPointOf(lights, nearestId) }
    return nearest
  }
  if (arrivedLight) {
    const held = heldDistance(lights, points, progress)
    if (held !== null) return held
    arrivedLight = null
  }
  return nearest
}

/** 到達判定（米）：此距離內的燈視為已到達，啟動遲滯。 */
const ARRIVED_M = 12
/** 駛過停車線後保留已到達燈的距離（米）：離開路口才切下一顆。 */
const HELD_PAST_M = 30

let arrivedLight: { id: string; stop: Point } | null = null

/** 燈的穩定身份：停車線（或燈柱）座標，同一顆燈逐幀不變。 */
function lightId(light: TrafficLight): string {
  const [lng, lat] = light.stop ?? light.at
  return `${lng.toFixed(6)},${lat.toFixed(6)}`
}

function stopPointOf(lights: readonly TrafficLight[], id: string): Point {
  const light = lights.find((each) => lightId(each) === id)
  return light ? fromLngLat(...(light.stop ?? light.at)) : [0, 0]
}

/**
 * 已到達燈的遲滯距離：仍在前方或身後 HELD_PAST_M 內、橫向偏離
 * 不大時回傳 max(0, 沿首段方向的前方距離)；已離開路口、換了
 * 路線（燈不在清單／離貨車太遠）回傳 null 放行下一顆。
 */
function heldDistance(
  lights: readonly TrafficLight[],
  points: readonly Point[],
  progress: Progress,
): number | null {
  if (!arrivedLight || points.length < 2) return null
  if (!lights.some((light) => lightId(light) === arrivedLight?.id)) return null
  const [stopX, stopZ] = arrivedLight.stop
  const [truckX, truckZ] = progress.at
  if (Math.hypot(stopX - truckX, stopZ - truckZ) > TRAFFIC_LIGHT_AHEAD_M) return null
  const [ax, az] = points[0]
  const [bx, bz] = points[1]
  const length = Math.hypot(bx - ax, bz - az)
  if (length === 0) return null
  const ahead = ((stopX - truckX) * (bx - ax) + (stopZ - truckZ) * (bz - az)) / length
  const lateral = Math.abs((stopX - truckX) * (bz - az) - (stopZ - truckZ) * (bx - ax)) / length
  if (ahead < -HELD_PAST_M || lateral > OFF_ROUTE_M + 5) return null
  return Math.max(0, ahead)
}

/** 清除停車線遲滯（測試與換地圖時用）。 */
export function resetTrafficLightHysteresis(): void {
  arrivedLight = null
}

/** 測速點（builder 67，併入 traffic-lights.json 以 kind 區分）：
 * offence trigger 中心或 speedcamera 模型位置；dir 為模型朝向，
 * 測速相機拍對向來車，朝向與路線反向者為顯示對象（Yu 2026-12-26
 * 根因：相機在對向車道，判定不應寫順向車道，應寫逆向車道顯示）。 */
export interface SpeedCamera {
  at: [number, number]
  dir: [number, number]
}

const cameraLoading = new Map<string, Promise<SpeedCamera[] | null>>()

export function loadSpeedCameras(url: string): Promise<SpeedCamera[] | null> {
  const cached = cameraLoading.get(url)
  if (cached) return cached
  const pending = (async (): Promise<SpeedCamera[] | null> => {
    try {
      const response = await fetch(url, { signal: AbortSignal.timeout(15_000) })
      if (!response.ok) return null
      const data: unknown = await response.json()
      const features = (data as { features?: unknown })?.features
      if (!Array.isArray(features)) return []
      return features.flatMap((feature) => {
        const f = feature as {
          geometry?: { type?: unknown; coordinates?: unknown }
          properties?: { kind?: unknown; dir?: unknown }
        }
        if (f.geometry?.type !== 'Point' || f.properties?.kind !== 'speed-camera') return []
        if (!finitePair(f.geometry.coordinates)) return []
        return [{ at: f.geometry.coordinates, dir: finitePair(f.properties.dir) ? f.properties.dir : [0, 0] }]
      })
    } catch {
      return null
    }
  })()
  cameraLoading.set(url, pending)
  void pending.then((data) => {
    if ((data === null || data.length === 0) && cameraLoading.get(url) === pending) cameraLoading.delete(url)
  })
  return pending
}

/** 測速點橫向篩選上限（米）：Yu 2026-12-26 破案——位置不準確，
 * 不是沒顯示。告示牌／灰盒子／prefab 起點節點可偏離路線數十米，
 * 對面車道相機更遠；橫向放寬至對向車道距離 200 米（分隔帶加
 * 對向全寬加模型偏移），200 米內一律投影到路線最近點顯示，
 * 逾此視為鄰路／平行路的點，不釘到本路線。 */
export const SPEED_CAMERA_LATERAL_M = 200
/** 相機朝向與路線方向點積門檻：小於 -0.35 為朝向逆向（拍對向
 * 來車，本路線駕駛員的提醒對象）；大於 0.35 為朝向同向（拍
 * 對面車流，與本路線無關，不顯示）；之間為橫交（告示牌牌面
 * 朝駕駛員）保留顯示。 */
/** 同一測速位置多來源（trigger／灰盒子／告示牌）投影里程相差
 * 此距離內視為同一顆，只留橫向偏差最小（位置最準）一顆，
 * 三角牌不重疊成串。 */
const SPEED_CAMERA_DEDUPE_M = 30
/** 已駛過保留（米，Yu 2026-12-26）：警告標誌留在相機真實地圖
 * 位置，貨車經過後相對後移，完全離開導航屏幕（約後方 500 米）
 * 才消失；不 clamp 貨車跟隨，亦不里程歸零即消失。 */
const SPEED_CAMERA_BEHIND_KEEP_M = 500
/** 逆向相機橫向門檻（米）：Yu 2026-12-26 劍橋 A14 實機更正——
 * 左邊黃盒子測對面車道、不是測他這邊，右側（中央分隔帶側）
 * 才是測他方向。故順向相機落在行駛側的反面：英國靠左時在
 * 路線右側（signedLateral 為正）、大陸靠右時在左側（為負），
 * 即 signedLateral 與 laneOffset 預期符號異號；同號且逾門檻者
 * 屬對向車道相機。中央分隔帶／龍門架相機橫向近零，保留。
 * dir 符號未證實（sign 節點四元數前向與模型鏡頭方向關係未定），
 * 不以點積符號硬排除；點積只證軸向沿路（|dot|>=0.35），橫交
 * 朝向（牌面朝駕駛員）保留，dir 未知（零向量）亦按橫向判定。 */
const OPPOSITE_CAMERA_LATERAL_M = 4
const CAMERA_AXIS_DOT = 0.35

function isOppositeCamera(
  hit: { signedLateral: number; dot: number; dirKnown: boolean },
  side: DrivingSide | null,
  paired = false,
): boolean {
  if (!side) return false
  if (hit.dirKnown && Math.abs(hit.dot) < CAMERA_AXIS_DOT) return false
  // 成對相機（里程相近、橫向異號）節點可貼近道路中心線，橫向
  // 只有數米（劍橋 1130 節點在車道上而非盒子模型處），4 米門檻
  // 會漏剔；成對證據成立時門檻降至 1 米。單顆中央分隔帶相機
  // 無成對證據，維持 4 米保留。
  const threshold = paired ? 1 : OPPOSITE_CAMERA_LATERAL_M
  return hit.signedLateral * expectedLaneOffsetSign(side) > threshold
}

/** 成對判定：里程 120 米內有橫向異號、兩者橫向皆逾 1 米的另一顆
 * 沿路相機，即雙向成對佈置（劍橋 A14 成對 1130 里程差約 60 米）。 */
function hasOppositePair(
  hit: CameraProjection,
  hits: readonly CameraProjection[],
): boolean {
  if (Math.abs(hit.signedLateral) < 1) return false
  return hits.some((other) =>
    other !== hit &&
    Math.abs(other.distance - hit.distance) <= 120 &&
    Math.abs(other.signedLateral) >= 1 &&
    Math.sign(other.signedLateral) !== Math.sign(hit.signedLateral))
}

interface CameraProjection {
  /** 投影到路線最近點的地面座標（三角牌釘在此處，不釘原始偏移點）。 */
  at: Point
  /** 沿路線里程距離（米），距離徽章以此為準，不用直線距離。 */
  distance: number
  lateral: number
  signedLateral: number
  /** 投影處路線方向（單位向量）。 */
  dir: [number, number]
  /** 相機方向與投影處路線方向的帶符號點積：正同向、負逆向、
   * 近零橫交（告示牌牌面朝駕駛員）。 */
  dot: number
  dirKnown: boolean
  /** 投影落在路線起點且原始點在起點後方（已駛過）。 */
  behind: boolean
  /** 原始點在起點後方的沿路距離（米，behind 時為正）。 */
  behindM: number
  /** 投影落在截斷終點且原始點在終點前方（逾前方範圍）。 */
  beyond: boolean
  /** 原始點在可用路線段外（後方段起點之前）：無真位置可釘。 */
  outsideRoute: boolean
}

/** 測速點投影到餘下路線折線的最近點（逐段夾 t 至 [0,1]，
 * 端點亦算最近點，不因原始點落在段外被整顆丟棄）。 */
function projectCamera(
  camera: SpeedCamera,
  points: readonly Point[],
  along: readonly number[],
): CameraProjection | null {
  const point = fromLngLat(...camera.at)
  const dirLength = Math.hypot(camera.dir[0], camera.dir[1])
  let nearest: CameraProjection | null = null
  for (let i = 1; i < points.length; i++) {
    const [ax, az] = points[i - 1]
    const [bx, bz] = points[i]
    const dx = bx - ax
    const dz = bz - az
    const lengthSquared = dx * dx + dz * dz
    if (lengthSquared === 0) continue
    const length = Math.sqrt(lengthSquared)
    const rawT = ((point[0] - ax) * dx + (point[1] - az) * dz) / lengthSquared
    const t = Math.min(1, Math.max(0, rawT))
    const projected: Point = [ax + dx * t, az + dz * t]
    const lateral = Math.hypot(projected[0] - point[0], projected[1] - point[1])
    const distance = along[i - 1] + length * t
    // 橫向最近者勝（嚴格最近，投影位置才準）；僅近乎完全等距
    // （平行折返兩段夾住原始點）取里程較近段。
    if (nearest && (lateral > nearest.lateral + 0.1 ||
      (lateral >= nearest.lateral - 0.1 && Math.abs(distance) >= Math.abs(nearest.distance)))) continue
    nearest = {
      at: projected,
      distance,
      lateral,
      signedLateral: ((point[0] - projected[0]) * -dz + (point[1] - projected[1]) * dx) / length,
      dir: [dx / length, dz / length],
      dot: dirLength > 0.5
        ? (camera.dir[0] * dx + camera.dir[1] * dz) / (dirLength * length)
        : 0,
      dirKnown: dirLength > 0.5,
      behind: distance < 0,
      behindM: distance < 0 ? -distance : 0,
      beyond: i === points.length - 1 && rawT > 1,
      outsideRoute: (i === 1 && rawT < 0) || (i === points.length - 1 && rawT > 1),
    }
  }
  return nearest
}

/**
 * 路線前方測速點：最近 max 個、aheadM 內。
 * 位置修正（Yu 2026-12-26）：原始點不準確（告示牌在路邊、灰盒子
 * 在對面車道、prefab 起點節點偏移），三角牌一律釘投影到路線的
 * 最近點，距離按沿路線里程，不按原始座標直線量度；橫向偏差只作
 * 篩選，放寬至 SPEED_CAMERA_LATERAL_M，逾此為鄰路點排除。
 * 順逆按相機所在側（Yu 2026-12-26 劍橋實機更正）：英國靠左
 * 順向相機在路線右側（中央分隔帶側）、大陸靠右在左側；左邊
 * 黃盒子測對面車道。朝向點積只證軸向沿路，不作硬排除。
 * 同一位置多來源只留一顆，
 * 優先逆向朝向且橫向偏差最小者。已駛過保留後方 500 米捲出屏幕才消失，位置不 clamp 貨車。
 */
/** 路線外接盒預篩（builder 81 防卡頓）：數據異常灌爆至數萬顆時，
 * 逐幀對每顆做全折線投影會令車機卡頓（Yu 2026-12-26 實機）。
 * 先以路線外接盒加橫向守衛邊距粗篩，盒外點橫向必然逾守衛，
 * 結果與全掃相同，正常顯示邏輯不變。 */
function routeBounds(points: readonly Point[], marginM: number) {
  let minX = Infinity, maxX = -Infinity, minZ = Infinity, maxZ = -Infinity
  for (const [x, z] of points) {
    if (x < minX) minX = x
    if (x > maxX) maxX = x
    if (z < minZ) minZ = z
    if (z > maxZ) maxZ = z
  }
  return { minX: minX - marginM, maxX: maxX + marginM, minZ: minZ - marginM, maxZ: maxZ + marginM }
}

function withinBounds(camera: SpeedCamera, bounds: ReturnType<typeof routeBounds>): boolean {
  const [x, z] = fromLngLat(...camera.at)
  return x >= bounds.minX && x <= bounds.maxX && z >= bounds.minZ && z <= bounds.maxZ
}

export function routeSpeedCameras(
  cameras: readonly SpeedCamera[],
  spans: Spans,
  progress: Progress,
  lights: readonly TrafficLight[] = [],
  max = 50,
  aheadM = 3000,
): RouteTrafficLight[] {
  const { points, along } = remainingRoute(spans, progress, aheadM, SPEED_CAMERA_BEHIND_KEEP_M)
  if (points.length < 2) return []
  const drivingSide = localDrivingSide(lights, progress.at)
  const bounds = routeBounds(points, SPEED_CAMERA_LATERAL_M)
  const projected: { camera: SpeedCamera; hit: CameraProjection }[] = []
  for (const camera of cameras) {
    if (!withinBounds(camera, bounds)) continue
    const hit = projectCamera(camera, points, along)
    if (!hit) continue
    // trigger 邏輯（Yu 2026-12-26）：offence trigger 是路面執法區，
    // 玩家經過該位置、方向沿路、超速才拍照——執法點本在車道上，
    // 黃盒子模型在對向車道旁，兩者靠去重綁成同一顆。顯示只設
    // 一道守衛：橫向 200 米內全顯示。投影里程在起點後方（相機
    // 在車旁／剛駛過、原始點偏移令投影略後）與逾路線截斷終點
    // 一律不擋——fix2 仍擋黃盒子，後方容忍 100 米與 beyond 排除
    // 正是剩餘硬門檻；橫向逾 200 米才視鄰路點排除，駛遠後橫向
    // 自然逾限消失。朝向不作硬排除（dir 符號未證實），只作去重
    // 優先：軸向沿路者（trigger 最長邊／模型朝向沿路）優先於
    // 橫交告示牌，執法位置為準、模型綁定同一顆。
    if (hit.lateral > SPEED_CAMERA_LATERAL_M) continue
    // 已駛過保留至後方 500 米捲出屏幕：位置為投影真位置（後方段
    // 沿已駛路線），不 clamp 貨車；逾 500 米才移除。
    if (hit.outsideRoute || hit.distance < -SPEED_CAMERA_BEHIND_KEEP_M) continue
    projected.push({ camera, hit })
  }
  // 順逆篩選（Yu 2026-12-26 fix3 成功後精修）：對向車道相機
  // 不顯示，只留順向；行駛側推斷不到時未知保留，不誤殺。
  // 成對證據須看齊全部候選，故收集後才篩。
  const allHits = projected.map((each) => each.hit)
  for (let i = projected.length - 1; i >= 0; i--) {
    const hit = projected[i].hit
    if (isOppositeCamera(hit, drivingSide, hasOppositePair(hit, allHits))) {
      projected.splice(i, 1)
    }
  }
  // 同位置多來源去重：軸向沿路（trigger 邏輯）優先，其次橫向
  // 偏差最小（位置最準），里程相差 SPEED_CAMERA_DEDUPE_M 內只留
  // 一顆。身份以投影位置 25 米格網為準，不用來源座標——去重
  // 勝出者逐幀翻轉時身份不變，穩定器／渲染鍵不重置（fix2 去重
  // 勝出者翻轉令身份逐幀變、確認計數歸零，是顯示不出的另一環）。
  projected.sort((a, b) =>
    Number(Math.abs(b.hit.dot) >= 0.35) - Number(Math.abs(a.hit.dot) >= 0.35) ||
    a.hit.lateral - b.hit.lateral ||
    a.hit.distance - b.hit.distance)
  const kept: { light: RouteTrafficLight; behindM: number }[] = []
  for (const { hit } of projected) {
    if (kept.some((each) => Math.abs(each.light.distance - hit.distance) < SPEED_CAMERA_DEDUPE_M)) continue
    kept.push({
      light: {
        at: hit.at,
        distance: hit.distance,
        dir: hit.dir,
        id: `cam@${Math.round(hit.at[0] / 25)},${Math.round(hit.at[1] / 25)}`,
      },
      behindM: hit.behind ? hit.behindM : 0,
    })
  }
  // 優先次序：前方點按里程先，車旁／剛駛過點（里程約零）排其後
  // 按後方距離——不讓已駛過點以 0 米佔滿顯示名額擋住前方真警告，
  // 亦不排除它（黃盒子在車旁仍要看見）。
  kept.sort((a, b) => Math.abs(a.light.distance) - Math.abs(b.light.distance))
  return kept.slice(0, max).map((each) => each.light)
}


/** UI 期望的地圖 builder 版本：52 起 traffic-lights.json 為 GeoJSON 直供，
 * 53 起帶停車線座標；54 起剔除虛擬燈；55 起恢復相位燈（實機證明含真燈）加路口成組篩選
 * （真燈不可漏，孤立相位剔除壓假陽性）；56 的資產 gate 實機誤殺真燈，
 * 57 起撤除剔除、證據只入診斷分佈供資產分類定版；58 出口段去重；
 * 59 去重分方向加同燈柱合併、聚合停車線取最上游，兩方向對稱；
 * 60 車道綁定：laneDir 精確車道方向加 laneOffset 橫向偏移（符號即
 * 行車側），順逆判定以車道方向為準、偏移守衛排除對向車道燈。
 * 封板清理（builder 84）：自檢診斷移除，數據版本由 companion 重建流程把關。 */
export const EXPECTED_MAP_BUILDER = 84
