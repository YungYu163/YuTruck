// 駕駛跟隨鏡頭的數學部分：遙測大約每秒送來二十次，鏡頭要在兩次更新之間
// 平滑移動，車頭永遠朝上；地圖轉向經過阻尼處理，避免抖動；車速愈高，
// 畫面拉得愈遠，讓前方路段維持相若的預覽時間。

/** 一次遙測取樣：貨車在某個時刻的位置、朝向與速度。 */
export interface TruckSample {
  /** 取樣抵達的時刻，毫秒（performance.now() 的時間基準）。 */
  time: number
  x: number
  /** 遊戲內的高度，米。 */
  y: number
  z: number
  /** 朝向，以「圈」為單位，自正北逆時針計算（遊戲遙測的原有表示法）。 */
  heading: number
  /** 車速，米／秒。 */
  speed: number
}

/**
 * 鏡頭刻意落後最新取樣的毫秒數。留這段緩衝，鏡頭在任何一刻都有
 * 前後兩個取樣可以插值，不必猜測尚未送達的位置。
 */
export const FOLLOW_DELAY_MS = 70

/** 把任意角度收回 0 至 360 度之間（不含 360）。 */
function wrapDegrees(degrees: number): number {
  return ((degrees % 360) + 360) % 360
}

/** 把數值夾在 0 與 1 之間。 */
function clamp01(value: number): number {
  return Math.min(1, Math.max(0, value))
}

/** 在 from 與 to 之間按比例 t 取值。 */
function mix(from: number, to: number, t: number): number {
  return from + (to - from) * t
}

/**
 * 把遊戲的朝向（圈、逆時針）換算成羅盤方位（度、自正北順時針），
 * 與 MapLibre 採用的方位表示一致。
 */
export function bearingOf(heading: number): number {
  return wrapDegrees((1 - heading) * 360)
}

/** 兩個方位之間的最短有號差（to 減 from），落在 -180 至 180 度之間。 */
export function bearingDelta(from: number, to: number): number {
  const raw = (to - from) % 360
  if (raw >= 180) return raw - 360
  if (raw < -180) return raw + 360
  return raw
}

/** 朝向（圈）之間的最短有號差，落在 -0.5 至 0.5 圈之間。 */
function headingDelta(from: number, to: number): number {
  return ((((to - from) % 1) + 1.5) % 1) - 0.5
}

/**
 * 貨車在指定時刻的狀態：在前後兩個取樣之間插值，轉向走最短的路。
 * 時刻早於第一個取樣時回傳第一個；晚於最後一個時停留在最後一個；
 * 完全沒有取樣時回傳 null。
 */
export function truckAt(samples: readonly TruckSample[], time: number): TruckSample | null {
  if (samples.length === 0) return null
  const last = samples[samples.length - 1]
  if (time >= last.time) return last
  if (time < samples[0].time) return samples[0]

  // 二分搜尋：找出時刻不晚於 time 的最後一個取樣，它與下一個取樣夾住 time。
  let lo = 0
  let hi = samples.length - 1
  while (lo < hi) {
    const mid = Math.ceil((lo + hi) / 2)
    if (samples[mid].time <= time) lo = mid
    else hi = mid - 1
  }
  const before = samples[lo]
  const after = samples[lo + 1]
  const span = after.time - before.time
  const t = span === 0 ? 1 : (time - before.time) / span
  const heading = before.heading + headingDelta(before.heading, after.heading) * t
  return {
    time,
    x: mix(before.x, after.x, t),
    y: mix(before.y, after.y, t),
    z: mix(before.z, after.z, t),
    heading: ((heading % 1) + 1) % 1,
    speed: mix(before.speed, after.speed, t),
  }
}

// 速度與縮放的對應：20 km/h 或以下用最接近的畫面，90 km/h 或以上
// 拉到最遠，中間以平滑曲線過渡，總共相差 1.3 個縮放級別。
const ZOOM_AT_REST = 17.2
const ZOOM_PULLBACK = 1.3
const SLOW_KMH = 20
const FAST_KMH = 90

/** 依車速決定縮放：市區貼近看路口，公路上拉遠看前方。 */
export function zoomForSpeed(speed: number): number {
  const kmh = Math.abs(speed) * 3.6
  const progress = clamp01((kmh - SLOW_KMH) / (FAST_KMH - SLOW_KMH))
  // smoothstep：兩端變化慢、中段變化快，避免縮放突然跳動。
  const eased = progress * progress * (3 - 2 * progress)
  return ZOOM_AT_REST - eased * ZOOM_PULLBACK
}

/**
 * 指數平滑：由 current 朝 target 靠近，tau 為時間常數（毫秒）。
 * 以實際經過的 dt 計算，結果與幀率無關。
 */
export function damp(current: number, target: number, dt: number, tau: number): number {
  const remaining = Math.exp(-dt / tau)
  return target + (current - target) * remaining
}

/** 方位版的平滑：沿最短的轉向靠近目標，結果收回 0 至 360 度。 */
export function dampBearing(current: number, target: number, dt: number, tau: number): number {
  const covered = 1 - Math.exp(-dt / tau)
  return wrapDegrees(current + bearingDelta(current, target) * covered)
}

/** 地圖鏡頭的姿態：中心點（經度、緯度）、縮放、方位（度）與傾斜（度）。 */
export interface CameraPose {
  center: [number, number]
  zoom: number
  bearing: number
  pitch: number
}

/** 回到貨車位置時，滑行過渡所需的毫秒數。 */
export const GLIDE_MS = 900

/** 玩家手動移開地圖後，隔多久（毫秒）自動滑回跟隨，做法與 CarPlay 相若。 */
export const AUTO_RECENTRE_MS = 15_000

/**
 * 跟隨鏡頭容許玩家偏離速度縮放的範圍（縮放級別）：可以拉遠看一整區，
 * 也可以推近看路口，但不致失去鏡頭對速度的反應。
 */
export const ZOOM_OFFSET_LIMITS: readonly [number, number] = [-4, 2]

/** 把縮放偏移夾在容許範圍內。 */
export function clampZoomOffset(offset: number): number {
  const [lowest, highest] = ZOOM_OFFSET_LIMITS
  return Math.min(highest, Math.max(lowest, offset))
}

/**
 * 若要在目前車速下停在指定縮放，需要多大的偏移。玩家瀏覽地圖時選定的
 * 縮放，回到跟隨後以偏移形式保留，之後仍隨車速增減。
 */
export function zoomOffsetFor(zoom: number, speed: number): number {
  return clampZoomOffset(zoom - zoomForSpeed(speed))
}

/** 滑行進度（0 至 1）的緩動：起步與收尾都放慢，中段較快。 */
export function easeInOut(t: number): number {
  const u = clamp01(t)
  return u < 0.5 ? 4 * u ** 3 : 1 - (-2 * u + 2) ** 3 / 2
}

// 兩個姿態「看起來一樣」的門檻：中心點 1e-7 度在此緯度約一厘米，
// 在最接近的縮放下也不到十分之一像素。把地圖移到同一姿態仍會
// 觸發整幀重繪，所以先在這裏擋下。
const SAME_CENTER_DEGREES = 1e-7
const SAME_ZOOM = 1e-4
const SAME_ANGLE = 1e-3

/** 兩個姿態在畫面上是否無從分辨，包括方位跨越正北的情況。 */
export function samePose(a: CameraPose, b: CameraPose): boolean {
  const checks: ReadonlyArray<readonly [number, number]> = [
    [Math.abs(a.center[0] - b.center[0]), SAME_CENTER_DEGREES],
    [Math.abs(a.center[1] - b.center[1]), SAME_CENTER_DEGREES],
    [Math.abs(a.zoom - b.zoom), SAME_ZOOM],
    [Math.abs(bearingDelta(a.bearing, b.bearing)), SAME_ANGLE],
    [Math.abs(a.pitch - b.pitch), SAME_ANGLE],
  ]
  return checks.every(([difference, limit]) => difference < limit)
}

/** 由 from 朝 to 走 t 比例（0 至 1）時的姿態，轉向走最短的路。 */
export function blendPose(from: CameraPose, to: CameraPose, t: number): CameraPose {
  return {
    center: [mix(from.center[0], to.center[0], t), mix(from.center[1], to.center[1], t)],
    zoom: mix(from.zoom, to.zoom, t),
    bearing: wrapDegrees(from.bearing + bearingDelta(from.bearing, to.bearing) * t),
    pitch: mix(from.pitch, to.pitch, t),
  }
}
