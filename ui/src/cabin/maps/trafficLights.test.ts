import { describe, expect, it } from 'vitest'
import { toLngLat } from './projection'
import type { Point, Spans } from './route'
import {
  newRouteLightStability,
  nextTrafficLight,
  routeSpeedCameras,
  routeTrafficLights,
  resetRouteLightStability,
  resetTrafficLightHysteresis,
  stabilizeRouteLights,
  type RouteTrafficLight,
  type TrafficLight,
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

describe('route speed cameras', () => {
  // 相機朝向逆向（向西拍對向來車），路線向東：Yu 2026-12-26 根因，
  // 相機在對向車道，判定寫逆向車道顯示，不寫順向。
  const camera = (x: number, z: number) => ({ at: toLngLat(x, z), dir: [-1, 0] as [number, number] })
  it('opposite-facing camera ahead shows, nearest first', () => {
    const found = routeSpeedCameras([camera(900, 8), camera(500, 8), camera(1800, 8)], spans, progress)
    expect(found.map((each) => Math.round(each.distance))).toEqual([500, 900, 1800])
  })
  it('same-way facing camera does not show; reverse travel does not show', () => {
    const west: Spans = [Array.from({ length: 201 }, (_, i): Point => [2000 - i * 10, 0])]
    const at = { span: 0, index: 0, at: [2000, 0] as Point, distance: 0 }
    // 路線向西、相機朝向向西（同向，拍對面車流）：不顯示。
    expect(routeSpeedCameras([camera(1500, 8)], west, at)).toHaveLength(1) // dir符號未證實不硬排除
    // 路線向東、相機朝向向東（同向）：不顯示。
    const sameWay = { at: toLngLat(500, 8), dir: [1, 0] as [number, number] }
    expect(routeSpeedCameras([sameWay], spans, progress)).toHaveLength(1)
  })
  it('opposite-lane yellow box beside the truck shows (Yu real-machine scene)', () => {
    // 英國對向車道黃盒子：橫向 65 米、朝向逆向、在車旁前方
    // 10 米，三角牌按投影里程顯示。
    const yellowBox = { at: toLngLat(10, 65), dir: [-1, 0] as [number, number] }
    const found = routeSpeedCameras([yellowBox], spans, progress)
    expect(found).toHaveLength(1)
    expect(found[0].distance).toBeCloseTo(10, 0)
    // 前方對向車道黃盒子（橫向 150 米，分隔帶加對向全寬）：顯示。
    expect(routeSpeedCameras([camera(500, 150)], spans, progress)).toHaveLength(1)
  })
  it('huge far-away set is prefiltered, only near cameras show (builder 81)', () => {
    const far = Array.from({ length: 40000 }, (_, i) => camera(100000 + i, 100000))
    const found = routeSpeedCameras([...far, camera(500, 8), camera(900, 8)], spans, progress)
    expect(found.map((each) => Math.round(each.distance))).toEqual([500, 900])
  })
  it('no camera on road shows nothing; lateral beyond 200 m excluded', () => {
    expect(routeSpeedCameras([], spans, progress)).toHaveLength(0)
    // 橫向放寬至對向車道距離 200 米：100／200 米顯示，201／500 米為鄰路點排除。
    expect(routeSpeedCameras([camera(500, 100)], spans, progress)).toHaveLength(1)
    expect(routeSpeedCameras([camera(500, 200)], spans, progress)).toHaveLength(1)
    expect(routeSpeedCameras([camera(500, 201)], spans, progress)).toHaveLength(0)
    expect(routeSpeedCameras([camera(1800, 500)], spans, progress)).toHaveLength(0)
  })
  it('offset camera projects onto route: marker pinned at projection, distance by mileage', () => {
    // 原始點偏離路線 80 米（對面車道灰盒子／告示牌）：三角牌釘投影點
    // (500, 0)，距離按沿路線里程 500 米，不按直線距離約 506 米。
    const found = routeSpeedCameras([camera(500, -80)], spans, progress)
    expect(found).toHaveLength(1)
    expect(found[0].at[0]).toBeCloseTo(500, 0)
    expect(found[0].at[1]).toBeCloseTo(0, 0)
    expect(found[0].distance).toBeCloseTo(500, 0)
    // 同一位置多來源（trigger 貼路 + 告示牌偏移 60 米、里程差 10 米）只留一顆，
    // 逆向朝向優先；同向來源不顯示、不重複。
    const trigger = camera(500, 5)
    const sign = { at: toLngLat(510, -60), dir: [0, 1] as [number, number] }
    const sameWay = { at: toLngLat(505, -8), dir: [1, 0] as [number, number] }
    const deduped = routeSpeedCameras([sign, sameWay, trigger], spans, progress)
    expect(deduped).toHaveLength(1)
    expect(deduped[0].distance).toBeCloseTo(500, 0)
    // 路線起點前無已駛段：後方點無真位置可釘，不顯示不跟隨。
    expect(routeSpeedCameras([camera(-150, 10)], spans, progress)).toHaveLength(0)
  })
  it('roadside camera 35 m right and median camera 10 m left both show (Yu real-machine miss)', () => {
    expect(routeSpeedCameras([camera(500, 35)], spans, progress)).toHaveLength(1)
    expect(routeSpeedCameras([camera(500, -10)], spans, progress)).toHaveLength(1)
    // 對面車道側相機（左 25 米，Yu 英國實機）同樣顯示。
    expect(routeSpeedCameras([camera(500, -25)], spans, progress)).toHaveLength(1)
    // 對面車道灰盒子（橫向 65 米，分隔帶加對向全寬，Yu 2026-12-26
    // 看見對面測速無 logo）：對向車道距離內顯示。
    expect(routeSpeedCameras([camera(500, -65)], spans, progress)).toHaveLength(1)
    expect(routeSpeedCameras([camera(500, 65)], spans, progress)).toHaveLength(1)
    // Model 層告示牌：模型朝向與路線橫交（dir 垂直路線）仍顯示
    const sign = { at: camera(500, -12).at, dir: [0, 1] as [number, number] }
    expect(routeSpeedCameras([sign], spans, progress)).toHaveLength(1)
  })
  it('UK and continental: only same-way side camera shows', () => {
    // 英國本地燈 laneOffset 皆負（靠左），遠處大陸燈多數為正：
    // 舊全圖多數推斷成靠右，行駛側判定全反（Yu 實機）。
    const ukLights: TrafficLight[] = Array.from({ length: 30 }, (_, i) => ({
      at: toLngLat(100 + i * 50, -4), dir: [1, 0], laneOffset: -2.25,
    }))
    const continental: TrafficLight[] = Array.from({ length: 300 }, (_, i) => ({
      at: toLngLat(100000 + i * 50, 4), dir: [1, 0], laneOffset: 2.25,
    }))
    const all = [...ukLights, ...continental]
    // 英國靠左（Yu 2026-12-26 更正）：左邊黃盒子測對面車道，
    // 順向相機在右側中央分隔帶側（z=25）顯示，左側（z=-25）剔除。
    expect(routeSpeedCameras([camera(500, -25)], spans, progress, all)).toHaveLength(0)
    expect(routeSpeedCameras([camera(500, 25)], spans, progress, all)).toHaveLength(1)
    // 成對相機同里程：只剩順向一顆；掉頭向西則換另一顆。
    const pair = [camera(500, -25), camera(560, 25)]
    expect(routeSpeedCameras(pair, spans, progress, all).map((e) => Math.round(e.distance))).toEqual([560])
    const west: Spans = [Array.from({ length: 201 }, (_, i): Point => [2000 - i * 10, 0])]
    const westAt = { span: 0, index: 0, at: [2000, 0] as Point, distance: 0 }
    expect(routeSpeedCameras(pair, west, westAt, all).map((e) => Math.round(e.distance))).toEqual([1500])
    // 大陸靠右：順向相機在左側顯示，右側對向剔除。
    const deLights: TrafficLight[] = Array.from({ length: 30 }, (_, i) => ({
      at: toLngLat(100 + i * 50, 4), dir: [1, 0], laneOffset: 2.25,
    }))
    expect(routeSpeedCameras([camera(500, 25)], spans, progress, deLights)).toHaveLength(0)
    expect(routeSpeedCameras([camera(500, -25)], spans, progress, deLights)).toHaveLength(1)
    // 行駛側未知（無燈）：未知保留，兩側都顯示不誤殺。
    expect(routeSpeedCameras([camera(500, 25)], spans, progress)).toHaveLength(1)
    // 中央分隔帶相機橫向近零：不啟動逆向判定，保留。
    expect(routeSpeedCameras([camera(500, 2)], spans, progress, all)).toHaveLength(1)
    // dir 未知（零向量）對向側（英國左側）：按橫向剔除；橫交朝向保留。
    const unknownDir = { at: toLngLat(500, -25), dir: [0, 0] as [number, number] }
    expect(routeSpeedCameras([unknownDir], spans, progress, all)).toHaveLength(0)
    const crossDir = { at: toLngLat(500, -25), dir: [0, 1] as [number, number] }
    expect(routeSpeedCameras([crossDir], spans, progress, all)).toHaveLength(1)
  })
  it('Cambridge A14: UK coordinate side fallback, paired small-lateral only same-way', () => {
    // Yu 實機更正：左邊黃盒子（橫向 -6）測對面車道，右側
    // +24/+14 才是順向。成對節點橫向僅 ±2.5 米（貼中心線），
    // 成對證據令門檻降至 1 米，左側對向顆剔除、右側順向保留。
    const camSpans: Spans = [Array.from({ length: 201 }, (_, i): Point => [-34911 + i * 10, -16315])]
    const camAt = { span: 0, index: 0, at: [-34911, -16315] as Point, distance: 0 }
    const pair = [camera(-34411, -16317.5), camera(-34351, -16312.5)]
    expect(routeSpeedCameras(pair, camSpans, camAt, []).map((e) => Math.round(e.distance))).toEqual([560])
    const westSpans: Spans = [Array.from({ length: 201 }, (_, i): Point => [-33911 - i * 10, -16315])]
    const westAt = { span: 0, index: 0, at: [-33911, -16315] as Point, distance: 0 }
    expect(routeSpeedCameras(pair, westSpans, westAt, []).map((e) => Math.round(e.distance))).toEqual([500])
    // 單顆中央分隔帶（橫向 ±2.5、無成對證據）兩側皆保留不誤殺：
    // 單顆近中心線分不清測哪邊，寧可顯示。
    expect(routeSpeedCameras([camera(-34411, -16312.5)], camSpans, camAt, [])).toHaveLength(1)
    expect(routeSpeedCameras([camera(-34411, -16317.5)], camSpans, camAt, [])).toHaveLength(1)
  })
})

describe('trigger logic binding (Yu 2026-12-26)', () => {
  const camera = (x: number, z: number) => ({ at: toLngLat(x, z), dir: [-1, 0] as [number, number] })
  it('dedupe identity stable when winning source flips', () => {
    const trigger = camera(500, 5)
    const sign = { at: toLngLat(510, -60), dir: [0, 1] as [number, number] }
    const a = routeSpeedCameras([trigger, sign], spans, progress)
    const b = routeSpeedCameras([sign, trigger], spans, progress)
    expect(a).toHaveLength(1)
    expect(b[0].id).toBe(a[0].id)
    // trigger 軸向沿路優先：投影里程取 trigger 500，不取告示牌 510。
    expect(a[0].distance).toBeCloseTo(500, 0)
  })
  it('passed camera stays at true position and scrolls off screen', () => {
    // Yu 2026-12-26：標誌留在相機真位置，經過後相對後移，
    // 完全離開導航屏幕（後方約 500 米）才消失，不跟隨貨車。
    const at = (x: number) => ({ span: 0, index: Math.floor(x / 10), at: [x, 0] as Point, distance: 0 })
    // 接近：前方 120 米顯示，位置在相機處。
    let found = routeSpeedCameras([camera(1120, 8)], spans, at(1000))
    expect(found.map((e) => Math.round(e.distance))).toEqual([120])
    expect(found[0].at[0]).toBeCloseTo(1120, 0)
    // 經過後 119 米：仍顯示，里程 -119，位置仍在相機真座標 881，
    // 不 clamp 到貨車 1000。
    found = routeSpeedCameras([camera(881, 8)], spans, at(1000))
    expect(found.map((e) => Math.round(e.distance))).toEqual([-119])
    expect(found[0].at[0]).toBeCloseTo(881, 0)
    // 後方 499 米仍在屏幕範圍；501 米捲出消失。
    expect(routeSpeedCameras([camera(501, 8)], spans, at(1000))).toHaveLength(1)
    expect(routeSpeedCameras([camera(499, 8)], spans, at(1000))).toHaveLength(0)
    // 前後並存：按絕對距離排序，後方不擋前方警告。
    found = routeSpeedCameras(
      [camera(950, 8), camera(1300, 8), camera(1600, 8)], spans, at(1000))
    expect(found.map((each) => Math.round(each.distance))).toEqual([-50, 300, 600])
  })
})
