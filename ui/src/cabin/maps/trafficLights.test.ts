import { describe, expect, it } from 'vitest'
import { toLngLat } from './projection'
import type { Point, Spans } from './route'
import {
  newRouteLightStability,
  nextTrafficLight,
  routeTrafficLights,
  resetRouteLightStability,
  resetTrafficLightHysteresis,
  stabilizeRouteLights,
  type RouteTrafficLight,
  trafficLightFault,
  trafficLightLoading,
  type TrafficLight,
  type TrafficLightChain,
} from './trafficLights'

/** A straight road east along z = 0, points every 10 m to x = 2 km. */
const spans: Spans = [Array.from({ length: 201 }, (_, i): Point => [i * 10, 0])]
const progress = { span: 0, index: 0, at: [0, 0] as Point, distance: 0 }

const light = (x: number, z: number, dir: [number, number]): TrafficLight => ({ at: toLngLat(x, z), dir })

describe('next traffic light along the route', () => {
  it('left-turn junction: oncoming light near the exit leg is excluded, same-way kept', () => {
    resetTrafficLightHysteresis()
    // 路線向北（z 遞減）至路口左轉向西。對向燈停車線在路口北側、
    // 貼近轉彎後西行段，方向向南；同向燈停車線在入路口前，方向向北。
    const turnSpans: Spans = [[[0, 200], [0, 100], [0, 0], [-100, 0], [-200, 0]]]
    const at = { span: 0, index: 0, at: [0, 200] as Point, distance: 0 }
    const oncoming = light(-40, -6, [0, 1])
    const sameWay = light(4, 30, [0, -1])
    const found = routeTrafficLights([oncoming, sameWay], turnSpans, at)
    expect(found).toHaveLength(1)
    expect(found[0].distance).toBeCloseTo(170, 0)
    // 折返平行兩段夾住停車線：歸屬歧義（對向段橫向相近）整顆排除，
    // 不讓後段救回逆向燈；明確靠同向段者保留。
    const foldSpans: Spans = [[[0, 0], [300, 0], [300, 8], [0, 8]]]
    const foldAt = { span: 0, index: 0, at: [0, 0] as Point, distance: 0 }
    expect(routeTrafficLights([light(150, 4.5, [-1, 0])], foldSpans, foldAt)).toHaveLength(0)
    expect(routeTrafficLights([light(150, 7, [-1, 0])], foldSpans, foldAt)).toHaveLength(1)
    resetTrafficLightHysteresis()
  })

  it('interpolates the truncation point on a long segment instead of dropping it', () => {
    resetTrafficLightHysteresis()
    // 一段 2 公里長 span：400 米截斷點在段中，段上 350 米的燈仍要找到。
    const longSpans: Spans = [[[0, 0], [2000, 0]]]
    expect(nextTrafficLight([light(350, 0, [1, 0])], longSpans, progress)).toBeCloseTo(350)
    // 截斷點以外的燈不算。
    expect(nextTrafficLight([light(450, 0, [1, 0])], longSpans, progress)).toBeNull()
  })

  it('holds an arrived light past the stop line instead of jumping to the next', () => {
    resetTrafficLightHysteresis()
    const lights = [light(100, 0, [1, 0]), light(300, 0, [1, 0])]
    const at = (x: number) => ({ span: 0, index: Math.floor(x / 10), at: [x, 0] as Point, distance: 0 })
    expect(nextTrafficLight(lights, spans, at(95))).toBeCloseTo(5)
    // 駛過停車線 10 米：仍保留已到達的燈（0），不跳去 300 米那顆。
    expect(nextTrafficLight(lights, spans, at(110))).toBe(0)
    // 離開路口（身後逾 30 米）才切下一顆。
    expect(nextTrafficLight(lights, spans, at(140))).toBeCloseTo(160)
    resetTrafficLightHysteresis()
  })

  it('rejects parallel-street lights beyond 10 m and shallow-angle lights', () => {
    resetTrafficLightHysteresis()
    expect(nextTrafficLight([light(150, 12, [1, 0])], spans, progress)).toBeNull()
    // 方向與路線夾角約 50 度（點積約 0.64）：不算同向。
    expect(nextTrafficLight([light(150, 0, [0.64, 0.77])], spans, progress)).toBeNull()
    expect(nextTrafficLight([light(150, 8, [1, 0])], spans, progress)).toBeCloseTo(150)
    resetTrafficLightHysteresis()
  })
  it('finds the nearest same-way light ahead', () => {
    const found = nextTrafficLight(
      [light(300, 4, [1, 0]), light(150, -4, [1, 0]), light(600, 0, [1, 0])],
      spans,
      progress,
    )
    expect(found).toBeCloseTo(150)
  })

  it('ignores oncoming, cross, off-route and passed lights', () => {
    const found = nextTrafficLight(
      [
        light(120, -6, [-1, 0]),
        light(180, 0, [0, 1]),
        light(200, 120, [1, 0]),
        light(-50, 0, [1, 0]),
      ],
      spans,
      progress,
    )
    expect(found).toBeNull()
  })

  it('measures to the stop line, not to a far-side pole', () => {
    // 燈柱在路口對面（180 米）、停車線在 150 米：膠囊距離取停車線。
    const farSide: TrafficLight = { at: toLngLat(180, -4), dir: [1, 0], stop: toLngLat(150, 0) }
    expect(nextTrafficLight([farSide], spans, progress)).toBeCloseTo(150)
    // 平行街道同向的燈偏離 20 米：不誤認成本路的燈。
    expect(nextTrafficLight([light(150, 20, [1, 0])], spans, progress)).toBeNull()
  })

  it('has nothing at the route end', () => {
    const end = { span: 0, index: 200, at: [2000, 0] as Point, distance: 0 }
    expect(nextTrafficLight([light(2100, 0, [1, 0])], spans, end)).toBeNull()
  })
})

describe('route-only traffic lights', () => {
  it('projects stop lines onto the route and takes the nearest three', () => {
    const lights = [
      light(1200, 3, [1, 0]),
      light(300, -4, [1, 0]),
      light(700, 2, [1, 0]),
      light(1600, 0, [1, 0]),
      light(500, 0, [-1, 0]),
    ]
    const found = routeTrafficLights(lights, spans, progress)
    expect(found.map((each) => Math.round(each.distance))).toEqual([300, 700, 1200])
    // Projected onto the route line (z = 0), not at the pole offset.
    expect(found[0].at[1]).toBeCloseTo(0)
    expect(found[0].at[0]).toBeCloseTo(300)
  })

  it('does not let a later return segment rescue an oncoming light', () => {
    // 路線東行後折返西行（平行路段 z=8）：逆向燈停車線在兩段之間，
    // 舊邏輯會被西行段救回顯示；新邏輯先定最近段（東行段）再驗同向。
    const loop: Spans = [[[0, 0], [600, 0], [600, 8], [0, 8]]]
    const oncoming = light(300, 4, [-1, 0])
    const sameWay = light(200, 2, [1, 0])
    const found = routeTrafficLights([oncoming, sameWay], loop, progress)
    expect(found.map((each) => Math.round(each.distance))).toEqual([200])
  })

  it('keeps same-way lights after a turn and rejects cross lights there', () => {
    // 路線東行 300 米後左轉北行（z 向南為正，北行 dir=[0,-1]）。
    const turn: Spans = [[[0, 0], [300, 0], [300, -600]]]
    const afterTurn = light(302, -200, [0, -1])
    const crossAfterTurn = light(302, -400, [1, 0])
    const oncomingAfterTurn = light(298, -300, [0, 1])
    const found = routeTrafficLights(
      [afterTurn, crossAfterTurn, oncomingAfterTurn],
      turn,
      progress,
    )
    expect(found.map((each) => Math.round(each.distance))).toEqual([500])
  })

  it('merges same-junction lights within 25 m', () => {
    const found = routeTrafficLights(
      [light(300, 2, [1, 0]), light(312, -3, [1, 0]), light(600, 0, [1, 0])],
      spans,
      progress,
    )
    expect(found.map((each) => Math.round(each.distance))).toEqual([300, 600])
  })
})

describe('traffic light display self-check', () => {
  const ok: TrafficLightChain = {
    listed: true,
    count: 34692,
    builder: 61,
    source: true,
    layer: true,
    image: true,
  }
  it('passes when every link is up, and while still loading', () => {
    expect(trafficLightFault(ok)).toBeNull()
    expect(trafficLightFault({ ...ok, count: undefined, layer: null, source: null, image: null })).toBeNull()
  })
  it('names the broken link', () => {
    expect(trafficLightFault({ ...ok, listed: false })).toBe('no-data-file')
    expect(trafficLightFault({ ...ok, builder: 52 })).toBe('builder-mismatch')
    expect(trafficLightFault({ ...ok, builder: null })).toBe('builder-mismatch')
    // 比期望新的數據放行，不誤報。
    expect(trafficLightFault({ ...ok, builder: 99 })).toBeNull()
    expect(trafficLightFault({ ...ok, count: null })).toBe('load-failed')
    // 合法空檔不掛故障；空檔加舊 builder 仍報版本。
    expect(trafficLightFault({ ...ok, count: 0 })).toBeNull()
    expect(trafficLightFault({ ...ok, count: 0, builder: 52 })).toBe('builder-mismatch')
    expect(trafficLightFault({ ...ok, source: false })).toBe('no-source')
    expect(trafficLightFault({ ...ok, layer: false })).toBe('no-layer')
    expect(trafficLightFault({ ...ok, image: false })).toBe('no-image')
    expect(trafficLightFault({ ...ok, sourceError: true })).toBe('source-error')
    expect(trafficLightFault({ ...ok, mapError: true })).toBe('map-error')
  })
  it('treats a not-yet-loaded source as loading, not ok and not a fault', () => {
    const chain = { ...ok, sourceLoaded: false }
    expect(trafficLightFault(chain)).toBeNull()
    expect(trafficLightLoading(chain)).toBe(true)
    expect(trafficLightLoading(ok)).toBe(false)
  })
})

describe('route light display stability', () => {
  const shown = (id: string, distance: number): RouteTrafficLight => ({
    at: [distance, 0],
    distance,
    dir: [1, 0],
    id,
  })

  it('a single-tick light never flashes on screen', () => {
    const state = newRouteLightStability()
    // 單幀誤入（進度跳段救回的逆向燈）：連續確認未滿，不顯示。
    expect(stabilizeRouteLights(state, [shown('a', 300)], 0)).toHaveLength(0)
    expect(stabilizeRouteLights(state, [], 200)).toHaveLength(0)
    // 真燈持續存在：第二次重算即顯示。
    expect(stabilizeRouteLights(state, [shown('a', 290)], 400)).toHaveLength(0)
    expect(stabilizeRouteLights(state, [shown('a', 280)], 600).map((l) => l.id)).toEqual(['a'])
  })

  it('a shown light survives transient empty computations', () => {
    const state = newRouteLightStability()
    stabilizeRouteLights(state, [shown('a', 300)], 0)
    stabilizeRouteLights(state, [shown('a', 290)], 200)
    // 進度一幀 null／跳段令重算為空：保留，不清空。
    expect(stabilizeRouteLights(state, [], 400).map((l) => l.id)).toEqual(['a'])
    expect(stabilizeRouteLights(state, [], 1000).map((l) => l.id)).toEqual(['a'])
    // 持續消失逾保留期才真正移除。
    expect(stabilizeRouteLights(state, [], 2000)).toHaveLength(0)
  })

  it('a light at the stop line drops at once when passed', () => {
    const state = newRouteLightStability()
    stabilizeRouteLights(state, [shown('a', 10)], 0)
    stabilizeRouteLights(state, [shown('a', 5)], 200)
    expect(stabilizeRouteLights(state, [], 400)).toHaveLength(0)
  })

  it('reset clears shown and pending lights', () => {
    const state = newRouteLightStability()
    stabilizeRouteLights(state, [shown('a', 300)], 0)
    stabilizeRouteLights(state, [shown('a', 290)], 200)
    resetRouteLightStability(state)
    expect(stabilizeRouteLights(state, [], 400)).toHaveLength(0)
  })
})

describe('lane-bound traffic lights (builder 60)', () => {
  // 馬爾摩南北雙向回歸場景：路口在 z=0..-60，北行車道 x=4、南行
  // 車道 x=-4（靠右行駛，laneOffset 皆正）。每方向各一顆順向燈，
  // 對向燈停車線在路口對面。北行只見北行燈、南行只見南行燈。
  const northLight: TrafficLight = {
    at: toLngLat(8, -2),
    dir: [0, -1],
    stop: toLngLat(4, 0),
    laneDir: [0, -1],
    laneOffset: 4,
  }
  const southLight: TrafficLight = {
    at: toLngLat(-8, -58),
    dir: [0, 1],
    stop: toLngLat(-4, -60),
    laneDir: [0, 1],
    laneOffset: 4,
  }
  const northbound: Spans = [[[4, 300], [4, -300]]]
  const northAt = { span: 0, index: 0, at: [4, 300] as Point, distance: 0 }
  const southbound: Spans = [[[-4, -360], [-4, 240]]]
  const southAt = { span: 0, index: 0, at: [-4, -360] as Point, distance: 0 }

  it('Malmö north-south: each direction sees only its own light', () => {
    const north = routeTrafficLights([northLight, southLight], northbound, northAt)
    expect(north.map((each) => Math.round(each.distance))).toEqual([300])
    const south = routeTrafficLights([northLight, southLight], southbound, southAt)
    expect(south.map((each) => Math.round(each.distance))).toEqual([300])
  })

  it('laneDir wins over the averaged dir; old data falls back to dir', () => {
    // 聚合平均 dir 被轉彎車道拉成北行，但精確車道方向是南行：
    // 北行路線不可見（舊判定只看 dir 會誤報順向）。
    const averaged: TrafficLight = { ...southLight, dir: [0, -1] }
    expect(routeTrafficLights([averaged], northbound, northAt)).toHaveLength(0)
    // 舊數據無 laneDir/laneOffset：退回 dir 判定，行為與 builder 59 同。
    const legacy: TrafficLight = { at: toLngLat(8, -2), dir: [0, -1], stop: toLngLat(4, 0) }
    expect(routeTrafficLights([legacy], northbound, northAt)).toHaveLength(1)
    const legacyOncoming: TrafficLight = { at: toLngLat(-8, -58), dir: [0, 1], stop: toLngLat(-4, -60) }
    expect(routeTrafficLights([legacyOncoming], northbound, northAt)).toHaveLength(0)
    // laneDir 異常（零向量）：退回 dir，不整顆丟棄。
    const broken: TrafficLight = { ...northLight, laneDir: [0, 0] }
    expect(routeTrafficLights([broken], northbound, northAt)).toHaveLength(1)
  })

  it('offset guard drops a rescued oncoming light, keeps adjacent-lane and divided-road lights', () => {
    // 東行路線 z=0。對向燈車道方向斜交（點積約 0.8 勉強合格）但
    // 停車線在路線左邊 8 米（靠右地區對向側、laneOffset 正）：排除。
    const rescued: TrafficLight = {
      at: toLngLat(150, -12),
      dir: [0.8, -0.6],
      stop: toLngLat(150, -8),
      laneDir: [0.8, -0.6],
      laneOffset: 2.25,
    }
    expect(routeTrafficLights([rescued], spans, progress)).toHaveLength(0)
    // 英國靠左鏡像：laneOffset 負、對向停車線在路線右邊 8 米：排除。
    const ukRescued: TrafficLight = {
      ...rescued,
      at: toLngLat(150, 12),
      stop: toLngLat(150, 8),
      laneDir: [0.8, 0.6],
      dir: [0.8, 0.6],
      laneOffset: -2.25,
    }
    expect(routeTrafficLights([ukRescued], spans, progress)).toHaveLength(0)
    // 相鄰同向車道停車線橫向 4.5 米：不誤殺。
    const adjacent: TrafficLight = {
      at: toLngLat(150, -9),
      dir: [0.8, -0.6],
      stop: toLngLat(150, -4.5),
      laneDir: [0.8, -0.6],
      laneOffset: 2.25,
    }
    expect(routeTrafficLights([adjacent], spans, progress)).toHaveLength(1)
    // 分隔道路 laneOffset 過大：守衛不啟動，強同向遠側真燈保留。
    const divided: TrafficLight = {
      at: toLngLat(150, -12),
      dir: [1, 0],
      stop: toLngLat(150, -8),
      laneDir: [1, 0],
      laneOffset: 10,
    }
    expect(routeTrafficLights([divided], spans, progress)).toHaveLength(1)
    // laneOffset 量不到（null）：守衛不啟動，只靠 laneDir 點積。
    const unknown: TrafficLight = { ...rescued, laneOffset: null }
    expect(routeTrafficLights([unknown], spans, progress)).toHaveLength(1)
  })
})
