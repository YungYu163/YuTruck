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
          properties?: { dir?: unknown; stop?: unknown; laneDir?: unknown; laneOffset?: unknown }
        }
        if (f.geometry?.type !== 'Point') return null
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

/** 餘下路線折線與逐點沿路線距離，截到前方 aheadM 為止。 */
function remainingRoute(
  spans: Spans,
  progress: Progress,
  aheadM: number,
): { points: Point[]; along: number[] } {
  const points: Point[] = [progress.at]
  const along: number[] = [0]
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
  // 交通規則校準：以整批燈偏移符號推斷行駛側（靠左英國/愛爾蘭、
  // 其餘靠右），偏移守衛符號以規則為準；推斷不到退回現行邏輯。
  const drivingSide = inferDrivingSide(lights.map((light) => light.laneOffset))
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

/** UI 期望的地圖 builder 版本：52 起 traffic-lights.json 為 GeoJSON 直供，
 * 53 起帶停車線座標；54 起剔除虛擬燈；55 起恢復相位燈（實機證明含真燈）加路口成組篩選
 * （真燈不可漏，孤立相位剔除壓假陽性）；56 的資產 gate 實機誤殺真燈，
 * 57 起撤除剔除、證據只入診斷分佈供資產分類定版；58 出口段去重；
 * 59 去重分方向加同燈柱合併、聚合停車線取最上游，兩方向對稱；
 * 60 車道綁定：laneDir 精確車道方向加 laneOffset 橫向偏移（符號即
 * 行車側），順逆判定以車道方向為準、偏移守衛排除對向車道燈。
 * 數據版本對不上時自檢直接寫明並提示重建，不讓圖標靜默消失。 */
export const EXPECTED_MAP_BUILDER = 61

/** 紅綠燈顯示鏈各環狀態（自檢用；null 為尚未知道，不當異常）。 */
export interface TrafficLightChain {
  /** 地圖清單有否紅綠燈檔案欄位。 */
  listed: boolean | null
  /** 數據檔案載入結果：顆數；null 載入失敗，undefined 載入中。 */
  count: number | null | undefined
  /** 數據 builder 版本；null 未記錄。 */
  builder: number | null
  /** 地圖圖層是否存在；null 地圖尚未建立。 */
  layer: boolean | null
  /** GeoJSON 來源是否存在；null 地圖尚未建立。 */
  source: boolean | null
  /** 圖標素材可否註冊（已註冊或可即時繪製）；null 地圖尚未建立。 */
  image: boolean | null
  /** GeoJSON 來源是否已載入完成（isSourceLoaded）；null 未知。 */
  sourceLoaded?: boolean | null
  /** 來源是否收到載入錯誤事件（與未載入分開：錯誤是真異常）。 */
  sourceError?: boolean
  /** 地圖查詢持續拋錯（樣式未載入以外）：真異常，不永久隱形。 */
  mapError?: boolean
}

export type TrafficLightFault =
  | 'no-data-file'
  | 'load-failed'
  | 'empty'
  | 'builder-mismatch'
  | 'no-source'
  | 'no-layer'
  | 'no-image'
  | 'source-error'
  | 'map-error'

/** 自檢判定：回傳第一個斷掉的環節；全通或尚在載入回 null。 */
export function trafficLightFault(chain: TrafficLightChain): TrafficLightFault | null {
  if (chain.listed === false) return 'no-data-file'
  // builder 未記錄（舊清單）或比期望舊：舊數據沒有停車線座標，
  // 圖標格式亦可能不同，不可靜默當正常。比期望新放行——新數據
  // 向後相容舊 UI，不因地圖先升級便誤報故障。
  if (chain.builder === null || chain.builder < EXPECTED_MAP_BUILDER) return 'builder-mismatch'
  if (chain.count === null) return 'load-failed'
  // count === 0 是合法空檔（該地圖確實沒有紅綠燈），不掛故障；
  // builder 不符已在上面先判定，空檔加舊版仍會報版本問題。
  if (chain.mapError) return 'map-error'
  if (chain.sourceError) return 'source-error'
  if (chain.source === false) return 'no-source'
  // 來源存在但未載入完成：尚在載入，不當異常（自檢顯示載入中，
  // 不報正常亦不報故障）；載入錯誤已由 sourceError 分開判定。
  if (chain.sourceLoaded === false) return null
  if (chain.layer === false) return 'no-layer'
  if (chain.image === false) return 'no-image'
  return null
}

/** 自檢是否仍在載入（未載入完成不可報正常，免假綠）。 */
export function trafficLightLoading(chain: TrafficLightChain): boolean {
  return (
    chain.count === undefined ||
    chain.layer === null ||
    chain.source === null ||
    chain.sourceLoaded === false ||
    chain.image === null
  )
}
