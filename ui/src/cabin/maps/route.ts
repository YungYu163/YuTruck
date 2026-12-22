/**
 * 路線幾何層：把主機傳來的遊戲 GPS 路線節點，變成地圖上可繪製的折線。
 *
 * 每一對相鄰節點之間是一段（span）。主機若已在遊戲檔案中找到路口內的
 * 實際車道走向，該段直接採用；否則以節點位置與方向生成道路曲線
 * （三次 Hermite，切線長度等於節點間距，與遊戲本身畫路的方式一致），
 * 令路線貼在路面中央而非直線切角。雙向分隔道路上，主機另給每個節點
 * 的橫移量，把線推到實際行駛的一側車道，節點之間平滑過渡。
 *
 * 本檔同時負責：貨車在路線上的進度定位與吸附顯示、未接上路線起點前
 * 的引導線、高架路段的繪製高度、路線前方截取，以及 Yu 定案的白色
 * 轉彎箭頭（貼合地形、實心粗箭身加大三角圓角箭頭）。
 */

/** 地面座標，單位米：x 向東、z 向南。 */
export type Point = [x: number, z: number]

/** 路線的一個地圖節點：位置與道路方向（方向可沿路任一邊）。 */
export interface RouteNode {
  position: Point
  forward: Point
}

/** 路線分段：`spans[i]` 是節點 `i` 到節點 `i + 1` 的折線點列。 */
export type Spans = Point[][]

// ── 向量小工具（全檔共用，運算次序固定） ─────────────────────────────

function vecAdd(a: Point, b: Point): Point {
  return [a[0] + b[0], a[1] + b[1]]
}

function vecSub(a: Point, b: Point): Point {
  return [a[0] - b[0], a[1] - b[1]]
}

function vecScale(a: Point, k: number): Point {
  return [a[0] * k, a[1] * k]
}

function vecDot(a: Point, b: Point): number {
  return a[0] * b[0] + a[1] * b[1]
}

/** 單位向量；零向量原樣回傳 [0, 0]，不產生 NaN。 */
function vecUnit(a: Point): Point {
  const length = Math.hypot(a[0], a[1])
  return length === 0 ? [0, 0] : [a[0] / length, a[1] / length]
}

/** 兩點直線距離（米）。 */
function distanceBetween(a: Point, b: Point): number {
  return Math.hypot(a[0] - b[0], a[1] - b[1])
}

/** 把數值夾在 0..1 之間。 */
function clamp01(value: number): number {
  return Math.min(1, Math.max(0, value))
}

/**
 * 折線的累計弧長表：`result[i]` 是起點沿折線走到第 `i` 點的距離，
 * 首項為 0。逐段累加，次序與逐點行走一致。
 */
function cumulativeLengths(points: readonly Point[]): number[] {
  const lengths = [0]
  for (let i = 1; i < points.length; i++) {
    lengths.push(lengths[i - 1] + distanceBetween(points[i], points[i - 1]))
  }
  return lengths
}

/**
 * 把一串分段接成一條折線：首段整段保留，其後每段去掉與前段重複的
 * 起點，令每個節點只出現一次。
 */
function joinSpans(spans: Spans): Point[] {
  return spans.flatMap((points, i) => (i === 0 ? points : points.slice(1)))
}

// ── 道路曲線與橫移 ───────────────────────────────────────────────────

/**
 * 遊戲式道路曲線：由 `p0` 沿 `f0` 方向出發、沿 `f1` 方向抵達 `p1`
 * 的三次 Hermite 曲線，約每 8 米取一點（最少 1 段、最多 64 段）。
 */
export function roadCurve(p0: Point, f0: Point, p1: Point, f1: Point): Point[] {
  const chordLength = distanceBetween(p1, p0)
  const [m0, m1] = [vecScale(f0, chordLength), vecScale(f1, chordLength)]
  const segmentCount = Math.min(64, Math.max(1, Math.ceil(chordLength / 8)))
  const curvePoints: Point[] = []
  for (let i = 0; i <= segmentCount; i++) {
    const t = i / segmentCount
    const [t2, t3] = [t * t, t * t * t]
    const [h00, h10, h01, h11] = [2 * t3 - 3 * t2 + 1, t3 - 2 * t2 + t, -2 * t3 + 3 * t2, t3 - t2]
    curvePoints.push([
      h00 * p0[0] + h10 * m0[0] + h01 * p1[0] + h11 * m1[0],
      h00 * p0[1] + h10 * m0[1] + h01 * p1[1] + h11 * m1[1],
    ])
  }
  return curvePoints
}

/**
 * 把折線向行進方向的右側橫移：起點移 `from` 米、終點移 `to` 米，
 * 中間按弧長比例平滑過渡；每點的橫移方向取其前後兩段的角平分方向，
 * 令彎位不扭曲（x 向東、z 向南，右側即把方向向量順時針轉九十度）。
 */
export function offsetLine(points: Point[], from: number, to: number): Point[] {
  const arcLengths = cumulativeLengths(points)
  const totalLength = arcLengths[arcLengths.length - 1]
  return points.map((vertex, i) => {
    const incoming = i > 0 ? vecUnit(vecSub(vertex, points[i - 1])) : null
    const outgoing = i + 1 < points.length ? vecUnit(vecSub(points[i + 1], vertex)) : null
    const bisector = vecUnit(vecAdd(incoming ?? [0, 0], outgoing ?? [0, 0]))
    const shiftAmount = totalLength > 0 ? from + ((to - from) * arcLengths[i]) / totalLength : from
    return [vertex[0] - bisector[1] * shiftAmount, vertex[1] + bisector[0] * shiftAmount]
  })
}

/**
 * 由節點列生成全部分段。路口段若 `paths` 有主機找出的實際車道走向
 * （以起始節點索引為鍵，終點已接回路線），直接採用；其餘段走道路
 * 曲線，再按 `shifts` 給的每節點右移量推到行駛車道一側。
 *
 * 節點的道路方向可能與行進方向相反（道路鋪設方向不定）：先逐節點
 * 用前後節點推算行進方向，方向相反者翻轉，曲線才不會繞圈。
 */
export function routeSpans(
  nodes: readonly RouteNode[],
  paths: ReadonlyMap<number, Point[]> = new Map(),
  shifts: ReadonlyMap<number, number> = new Map(),
): Spans {
  const facingAlong = nodes.map((node, i) => {
    const prevPosition = nodes[i - 1]?.position
    const nextPosition = nodes[i + 1]?.position
    const travelDirection = vecAdd(
      prevPosition ? vecUnit(vecSub(node.position, prevPosition)) : [0, 0],
      nextPosition ? vecUnit(vecSub(nextPosition, node.position)) : [0, 0],
    )
    return vecDot(node.forward, travelDirection) < 0 ? vecScale(node.forward, -1) : node.forward
  })
  return nodes.slice(1).map((node, i) => {
    const junctionPath = paths.get(i)
    if (junctionPath) return junctionPath
    const roadLine = roadCurve(nodes[i].position, facingAlong[i], node.position, facingAlong[i + 1])
    const [shiftFrom, shiftTo] = [shifts.get(i) ?? 0, shifts.get(i + 1) ?? 0]
    return shiftFrom === 0 && shiftTo === 0 ? roadLine : offsetLine(roadLine, shiftFrom, shiftTo)
  })
}

// ── 貨車在路線上的位置 ───────────────────────────────────────────────

/**
 * 貨車沿路線的進度：位於分段 `span` 內、第 `index` 點與下一點之間，
 * 路線上的最近點為 `at`，與貨車相距 `distance` 米。
 */
export interface Progress {
  span: number
  index: number
  at: Point
  distance: number
}

/**
 * 搜尋貨車位置時，由主機回報的下一個節點起向後多看的分段數：
 * 主機約每半秒回報一次，其間貨車可能已駛過數段短分段。
 */
const LOOKAHEAD_SPANS = 3

/**
 * 方向餘弦門檻：某段路線與貨車朝向的夾角餘弦低於此值（約 120 度
 * 以上）視為逆向。路線經圓環折返時，去程與回程幾乎重疊，只能靠
 * 貨車朝向分辨它在哪一程。
 */
const REVERSE_COSINE = -0.5

/** 線段 `a`–`b` 上離 `p` 最近的點（投影夾在線段範圍內）。 */
function nearestOnSegment(a: Point, b: Point, p: Point): Point {
  const segmentVector = vecSub(b, a)
  const lengthSquared = vecDot(segmentVector, segmentVector)
  const ratio = lengthSquared === 0 ? 0 : clamp01(vecDot(vecSub(p, a), segmentVector) / lengthSquared)
  return [a[0] + segmentVector[0] * ratio, a[1] + segmentVector[1] * ratio]
}

/**
 * 定位貨車在路線上的進度：在主機回報的下一個節點 `next` 附近數段
 * 內，找與貨車朝向 `facing`（單位向量，可省略）同向的最近點；
 * 若同向者皆無（例如已掉頭離開路線），退而取任何方向的最近點。
 * 距離相同時取較後者——貨車站在節點上即視為已駛過該節點。
 */
export function progressOf(spans: Spans, next: number, truck: Point, facing?: Point): Progress | null {
  if (spans.length === 0) return null
  const firstSpan = Math.min(Math.max(next - 1, 0), spans.length - 1)
  const lastSpan = Math.min(firstSpan + LOOKAHEAD_SPANS, spans.length - 1)
  let sameWay: Progress | null = null
  let anyWay: Progress | null = null
  for (let spanIndex = firstSpan; spanIndex <= lastSpan; spanIndex++) {
    const spanPoints = spans[spanIndex]
    for (let pointIndex = 0; pointIndex < spanPoints.length - 1; pointIndex++) {
      const [segStart, segEnd] = [spanPoints[pointIndex], spanPoints[pointIndex + 1]]
      const nearest = nearestOnSegment(segStart, segEnd, truck)
      const gap = distanceBetween(nearest, truck)
      const found = { span: spanIndex, index: pointIndex, at: nearest, distance: gap }
      if (!anyWay || gap <= anyWay.distance) anyWay = found
      const runsAgainst = facing !== undefined && vecDot(vecUnit(vecSub(segEnd, segStart)), facing) < REVERSE_COSINE
      if (!runsAgainst && (!sameWay || gap <= sameWay.distance)) sameWay = found
    }
  }
  return sameWay ?? anyWay
}

/**
 * 吸附顯示的距離界線（米）：離路線不超過 `SNAP_FULL_WITHIN` 時貨車圖標
 * 完全貼在路線（路中央）上，超過 `SNAP_NONE_BEYOND` 則顯示真實位置，
 * 兩者之間平滑過渡，駛入駛出路線都不會跳動。寬路的車道偏移
 * 遠在此範圍之內。
 */
const SNAP_FULL_WITHIN = 10
const SNAP_NONE_BEYOND = 18

/**
 * 貨車在地圖上的顯示位置：按離路線距離在真實位置與路線最近點
 * 之間插值。朝向仍用貨車自身航向，路口彎折處圖標轉動更平滑。
 */
export function snapToRoute(progress: Progress, truck: Point): Point {
  const snapWeight = clamp01((SNAP_NONE_BEYOND - progress.distance) / (SNAP_NONE_BEYOND - SNAP_FULL_WITHIN))
  return [truck[0] + (progress.at[0] - truck[0]) * snapWeight, truck[1] + (progress.at[1] - truck[1]) * snapWeight]
}

/** 路線頭段：由貨車進度點起，至所在分段的終點。已駛過部分不繪製。 */
export function headLine(spans: Spans, progress: Progress): Point[] {
  return [progress.at, ...spans[progress.span].slice(progress.index + 1)]
}

/** 貨車離路線起點至少要差多少米（沿路線方向計），才畫引導線接上。 */
const APPROACH_MIN_METRES = 1

/**
 * 引導線：遊戲由貨車前方節點開始規劃路線，該起點可能遠在畫面外；
 * 貨車尚未駛到起點前，畫一條由貨車沿其所在道路接上起點的曲線
 * （出發沿貨車朝向 `facing`、抵達沿路線首段方向），令路線看起來
 * 由車身開始。貨車已在路線上、或朝向背離起點時回傳 null。
 */
export function approachLine(spans: Spans, progress: Progress, truck: Point, facing: Point): Point[] | null {
  const firstSpan = spans[0]
  if (progress.span !== 0 || progress.index !== 0 || !firstSpan || firstSpan.length < 2) return null
  const routeStart = firstSpan[0]
  const routeDirection = vecUnit(vecSub(firstSpan[1], routeStart))
  const toStart = vecSub(routeStart, truck)
  if (
    vecDot(toStart, routeDirection) < APPROACH_MIN_METRES ||
    vecDot(toStart, facing) <= 0 ||
    vecDot(routeDirection, facing) <= 0
  )
    return null
  return roadCurve(truck, facing, routeStart, routeDirection)
}

// ── 高架路段的繪製高度 ───────────────────────────────────────────────

/** 路線各點在平面地圖之上繪製的高度（米），以點物件本身為鍵。 */
export type Heights = ReadonlyMap<Point, number>

/**
 * 查詢某地面座標附近的高架路面：`near` 是預期中的遊戲內高度，
 * `reach` 是容許偏差；命中時回傳繪製高度 `drawn` 與遊戲高度
 * `game`，否則 null。由渲染層提供。
 */
export type SurfaceAt = (x: number, z: number, near: number, reach: number) => { drawn: number; game: number } | null

/** 路線點與預期高度的容許偏差（米）：小於上下層道路的高度差，避免認錯層。 */
const SURFACE_TOLERANCE = 4
/**
 * 兩段高架之間可自動補高的最大間隙（米）：緊彎處路線點偶爾落在
 * 路面邊緣外的縫隙，短間隙按兩端高度插值補上，長段離開高架則不補。
 */
const SURFACE_GAP_MAX = 30

/**
 * 求路線各點的繪製高度。同一平面位置可能有多層道路，只能靠高度
 * 分辨：每段由其起點節點的遊戲高度出發，逐點在預期高度附近找
 * 路面，命中後以下一點的預期高度跟隨已找到的路面；未命中則按
 * 兩端節點高度線性推測。之後再把高架點之間不超過
 * `SURFACE_GAP_MAX` 的短間隙插值補齊。
 */
export function routeHeights(spans: Spans, game: readonly number[], surfaceAt: SurfaceAt): Heights {
  const heightByPoint = new Map<Point, number>()
  spans.forEach((spanPoints, spanIndex) => {
    const [gameFrom, gameTo] = [game[spanIndex] ?? 0, game[spanIndex + 1] ?? game[spanIndex] ?? 0]
    let trackedGameHeight: number | null = null
    spanPoints.forEach((vertex, vertexIndex) => {
      const expectedHeight =
        trackedGameHeight ?? gameFrom + ((gameTo - gameFrom) * vertexIndex) / Math.max(spanPoints.length - 1, 1)
      const surface = surfaceAt(vertex[0], vertex[1], expectedHeight, SURFACE_TOLERANCE)
      trackedGameHeight = surface?.game ?? null
      if (surface) heightByPoint.set(vertex, surface.drawn)
    })
  })
  const flattened = spans.flat()
  let lastKnownIndex = -1
  let gapSoFar = 0
  flattened.forEach((vertex, vertexIndex) => {
    if (vertexIndex > 0) gapSoFar += distanceBetween(vertex, flattened[vertexIndex - 1])
    const knownHeight = heightByPoint.get(vertex)
    if (knownHeight === undefined) return
    if (lastKnownIndex >= 0 && vertexIndex > lastKnownIndex + 1 && gapSoFar <= SURFACE_GAP_MAX) {
      const gapStartHeight = heightByPoint.get(flattened[lastKnownIndex]) ?? 0
      for (let gapIndex = lastKnownIndex + 1; gapIndex < vertexIndex; gapIndex++) {
        heightByPoint.set(
          flattened[gapIndex],
          gapStartHeight +
            ((knownHeight - gapStartHeight) * (gapIndex - lastKnownIndex)) / (vertexIndex - lastKnownIndex),
        )
      }
    }
    lastKnownIndex = vertexIndex
    gapSoFar = 0
  })
  return heightByPoint
}

/** 貨車進度點的繪製高度：按其在相鄰兩路線點之間的位置插值。 */
export function heightOnSpan(points: readonly Point[], progress: Progress, heights: Heights): number {
  const [segStart, segEnd] = [points[progress.index], points[progress.index + 1]]
  const [heightFrom, heightTo] = [heights.get(segStart) ?? 0, heights.get(segEnd) ?? 0]
  const segmentLength = distanceBetween(segEnd, segStart)
  const alongSegment = distanceBetween(progress.at, segStart)
  return segmentLength > 0 ? heightFrom + ((heightTo - heightFrom) * alongSegment) / segmentLength : heightFrom
}

/** 一段高架路線：每點為 x、z 與繪製高度。 */
export type RaisedLine = [x: number, z: number, height: number][]

/**
 * 把折線按高度切成平面段與高架段：高架段向兩端各多包一點，令其
 * 起訖與相鄰平面段銜接（渲染時高架段墊在平面之上連續過渡）；
 * 平面段至少兩點才保留。
 */
export function cutRaised(
  line: Point[],
  heightOf: (vertex: Point) => number,
): { flat: Point[][]; raised: RaisedLine[] } {
  const flatStretches: Point[][] = []
  const raisedStretches: RaisedLine[] = []
  const isRaisedAt = (cursor: number) => heightOf(line[cursor]) > 0
  let cursor = 0
  while (cursor < line.length) {
    const runStart = cursor
    if (isRaisedAt(cursor)) {
      while (cursor < line.length && isRaisedAt(cursor)) cursor++
      const paddedRun = line.slice(Math.max(runStart - 1, 0), Math.min(cursor + 1, line.length))
      raisedStretches.push(paddedRun.map((vertex) => [vertex[0], vertex[1], heightOf(vertex)]))
    } else {
      while (cursor < line.length && !isRaisedAt(cursor)) cursor++
      if (cursor - runStart > 1) flatStretches.push(line.slice(runStart, cursor))
    }
  }
  return { flat: flatStretches, raised: raisedStretches }
}

// ── 路線前方截取 ─────────────────────────────────────────────────────

/** 分段 `span` 之後至路線終點的折線（頭段另行繪製，隨貨車移動）。 */
export function restLine(spans: Spans, span: number): Point[] {
  return joinSpans(spans.slice(span + 1))
}

/**
 * 由分段 `span` 起沿路線取 `metres` 米長的折線，尾端在段內按比例
 * 截斷；路線不足該長度時取至終點。
 */
export function routeAhead(spans: Spans, span: number, metres: number): Point[] {
  const flattened = joinSpans(spans.slice(span))
  if (flattened.length < 2) return flattened
  const taken: Point[] = [flattened[0]]
  let remaining = metres
  for (let i = 1; i < flattened.length && remaining > 0; i++) {
    const [segStart, segEnd] = [flattened[i - 1], flattened[i]]
    const segmentLength = distanceBetween(segEnd, segStart)
    if (segmentLength <= remaining) {
      taken.push(segEnd)
    } else {
      const ratio = remaining / segmentLength
      taken.push([segStart[0] + (segEnd[0] - segStart[0]) * ratio, segStart[1] + (segEnd[1] - segStart[1]) * ratio])
    }
    remaining -= segmentLength
  }
  return taken
}

// ── 白色轉彎箭頭（Yu 定案款式，幾何不動） ────────────────────────────

/**
 * 路線上的白色轉彎箭頭標記：位置 `at`、指向方位 `bearing`
 * （羅盤方位，北起順時針度數），以及最接近的路線點 `near`
 * （供查高架高度）。
 */
export interface TurnArrow {
  at: Point
  bearing: number
  near: Point
}

/**
 * 轉彎箭頭的落點：在進入路口的節點 `node` 之後那段路線約一半處
 * （至少深入 8 米、至多 45 米，長匝道也在轉彎附近標示而非匝道
 * 末端），該處路線已開始彎向轉彎方向，箭頭沿線指向。節點超出
 * 路線範圍時回傳 null。
 */
export function turnArrowAt(spans: Spans, node: number): TurnArrow | null {
  const entrySpan = spans[node]
  if (!entrySpan || entrySpan.length < 2) return null
  const flattened = joinSpans(spans.slice(node))
  if (flattened.length < 2) return null
  const entryLengths = cumulativeLengths(entrySpan)
  const entryLength = entryLengths[entryLengths.length - 1]
  const targetDistance = Math.min(45, Math.max(8, entryLength * 0.55))
  let walkedDistance = 0
  for (let i = 1; i < flattened.length; i++) {
    const [segStart, segEnd] = [flattened[i - 1], flattened[i]]
    const segmentLength = distanceBetween(segEnd, segStart)
    if (segmentLength === 0) continue
    if (walkedDistance + segmentLength >= targetDistance || i === flattened.length - 1) {
      const ratio = clamp01((targetDistance - walkedDistance) / segmentLength)
      const arrowAt: Point = [
        segStart[0] + (segEnd[0] - segStart[0]) * ratio,
        segStart[1] + (segEnd[1] - segStart[1]) * ratio,
      ]
      const bearing = ((Math.atan2(segEnd[0] - segStart[0], -(segEnd[1] - segStart[1])) * 180) / Math.PI + 360) % 360
      return { at: arrowAt, bearing, near: ratio < 0.5 ? segStart : segEnd }
    }
    walkedDistance += segmentLength
  }
  return null
}

/** 貼合地形的白色轉彎箭頭：箭身就是路線本身的一段折線，逐點沿實際路形彎折。 */
export interface TurnArrowPath {
  /** 箭身折線（入路口前至出路口後，約每 2 米一點，全部落在路線幾何上）。 */
  line: Point[]
  /**
   * 箭頭實心三角多邊形（圓角取樣後的環，首尾不重複），按箭身末端切線生成；
   * Yu 2026-12-21 選定的款式——實心粗箭身加大三角箭頭、圓角——與轉向卡
   * ManeuverGlyph 同一畫法。繪製時白色填色加深色描邊墊底。
   */
  head: Point[]
  /** 路口節點在 line 中的位置（0..1），供測試與除錯。 */
  nodeAt: number
}

/** 箭身在路口前／後各取多少米：夠看清彎向，又不蓋住整段路線。 */
const ARROW_REACH_BEFORE = 75
const ARROW_REACH_AFTER = 75
/** 箭身取樣間距（米）：路線點本身約每 8 米，加密到 2 米令彎折平滑貼路。 */
const ARROW_SAMPLE_STEP = 2

/**
 * 貼合地形算法：以路口節點 `node` 為中心，沿路線折線（spans 展平、去重接點）
 * 向前後各走 ARROW_REACH_BEFORE／ARROW_REACH_AFTER 米（乘 zoomScale：地圖縮小時放大地理尺寸，
 * 螢幕上保持明顯），逐段按弧長取樣（線性插值落在原折線段上，不平滑、
 * 不抄近路），箭身因此與藍色行車線逐點重合——路怎樣彎，箭怎樣彎，包括
 * 迴旋處與匝道。箭頭按末端約 16 米的平均切線定向，樣式是 Yu 2026-12-21
 * 選定的款式（他給的參考圖），與轉向卡 ManeuverGlyph 統一：實心粗箭身
 * 均勻不漸細、圓頭圓角，箭頭是實心大三角、圓角——尖端伸出箭身末端
 * 24 米、底邊在末端後 16 米、翼寬各 30 米（頭寬 60、頭深 40），
 * 小駕駛屏幕一眼看清。路線太短或節點不存在回傳 null。
 */
export function turnArrowPath(spans: Spans, node: number, zoomScale = 1): TurnArrowPath | null {
  const scaleFactor = Math.min(4, Math.max(1, zoomScale))
  if (!spans[node] || spans[node].length < 2) return null
  // 展平並記下路口節點（spans[node] 起點）在展平折線中的索引。
  const flattened: Point[] = []
  let nodePositionIndex = -1
  spans.forEach((spanPoints, spanIndex) => {
    if (spanIndex === node) nodePositionIndex = flattened.length === 0 ? 0 : flattened.length - 1
    spanPoints.forEach((vertex, i) => {
      if (spanIndex > 0 && i === 0) return
      flattened.push(vertex)
    })
  })
  if (nodePositionIndex < 0 || flattened.length < 2) return null
  // 累計弧長。
  const arcLengths = cumulativeLengths(flattened)
  const nodeArcLength = arcLengths[nodePositionIndex]
  const windowStart = Math.max(0, nodeArcLength - ARROW_REACH_BEFORE * scaleFactor)
  const windowEnd = Math.min(arcLengths[arcLengths.length - 1], nodeArcLength + ARROW_REACH_AFTER * scaleFactor)
  if (windowEnd - windowStart < 32 * scaleFactor || windowEnd - nodeArcLength < 12 * scaleFactor) return null
  // 按弧長逐點取樣：每點都插值在原折線段上，保證貼路。
  const pointAtArc = (arcDistance: number): Point => {
    let i = 1
    while (i < arcLengths.length - 1 && arcLengths[i] < arcDistance) i++
    const segmentArcLength = arcLengths[i] - arcLengths[i - 1]
    const ratio = segmentArcLength === 0 ? 0 : (arcDistance - arcLengths[i - 1]) / segmentArcLength
    return [
      flattened[i - 1][0] + (flattened[i][0] - flattened[i - 1][0]) * ratio,
      flattened[i - 1][1] + (flattened[i][1] - flattened[i - 1][1]) * ratio,
    ]
  }
  const shaft: Point[] = []
  for (let arcCursor = windowStart; arcCursor < windowEnd; arcCursor += ARROW_SAMPLE_STEP)
    shaft.push(pointAtArc(arcCursor))
  shaft.push(pointAtArc(windowEnd))
  // 末端切線：取最後約 16 米的平均方向，避免單段抖動令箭頭歪斜。
  const tangentTail = pointAtArc(Math.max(windowStart, windowEnd - 16 * scaleFactor))
  const shaftEnd = shaft[shaft.length - 1]
  const endDirection = vecUnit(vecSub(shaftEnd, tangentTail))
  if (endDirection[0] === 0 && endDirection[1] === 0) return null
  const sideDirection: Point = [-endDirection[1], endDirection[0]]
  // 實心大三角箭頭（Yu 款式，轉向卡同款）：尖端在前、底邊兩翼在後，圓角。
  const headTip = vecAdd(shaftEnd, vecScale(endDirection, 24 * scaleFactor))
  const headBase = vecAdd(shaftEnd, vecScale(endDirection, -16 * scaleFactor))
  const headRing = roundedHeadRing(
    headTip,
    vecAdd(headBase, vecScale(sideDirection, 30 * scaleFactor)),
    vecAdd(headBase, vecScale(sideDirection, -30 * scaleFactor)),
    7 * scaleFactor,
  )
  return { line: shaft, head: headRing, nodeAt: (nodeArcLength - windowStart) / (windowEnd - windowStart) }
}

/**
 * 三角形三頂點圓角化：每角以半徑 radius 的圓弧取樣（二次貝塞爾
 * 近似，每角取三個中間點），回傳環點列（首尾不重複）。
 */
function roundedHeadRing(a: Point, b: Point, c: Point, radius: number): Point[] {
  const vertices: Point[] = [a, b, c]
  const outline: Point[] = []
  for (let i = 0; i < 3; i++) {
    const vertex = vertices[i]
    const prevVertex = vertices[(i + 2) % 3]
    const nextVertex = vertices[(i + 1) % 3]
    const incoming = vecUnit(vecSub(vertex, prevVertex))
    const outgoing = vecUnit(vecSub(nextVertex, vertex))
    const cutLength = Math.min(radius, distanceBetween(vertex, prevVertex) / 3, distanceBetween(nextVertex, vertex) / 3)
    const arcStart = vecAdd(vertex, vecScale(incoming, -cutLength))
    const arcEnd = vecAdd(vertex, vecScale(outgoing, cutLength))
    outline.push(arcStart)
    for (let sample = 1; sample < 4; sample++) {
      const ratio = sample / 4
      const inverseRatio = 1 - ratio
      outline.push([
        inverseRatio * inverseRatio * arcStart[0] + 2 * inverseRatio * ratio * vertex[0] + ratio * ratio * arcEnd[0],
        inverseRatio * inverseRatio * arcStart[1] + 2 * inverseRatio * ratio * vertex[1] + ratio * ratio * arcEnd[1],
      ])
    }
    outline.push(arcEnd)
  }
  return outline
}
