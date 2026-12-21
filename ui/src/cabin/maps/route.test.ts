import { describe, expect, it } from 'vitest'
import {
  approachLine,
  cutRaised,
  headLine,
  heightOnSpan,
  type Point,
  progressOf,
  restLine,
  routeAhead,
  roadCurve,
  routeHeights,
  type RouteNode,
  routeSpans,
  snapToRoute,
  turnArrowAt,
  turnArrowPath,
  type SurfaceAt,
} from './route'

const node = (x: number, z: number, fx: number, fz: number): RouteNode => ({ position: [x, z], forward: [fx, fz] })

describe('roadCurve', () => {
  it('runs straight between nodes facing each other along the road, a point every 8 m', () => {
    const points = roadCurve([0, 0], [1, 0], [80, 0], [1, 0])
    expect(points).toHaveLength(11)
    expect(points[0]).toEqual([0, 0])
    expect(points[10]).toEqual([80, 0])
    for (const [, z] of points) expect(z).toBeCloseTo(0)
  })

  it('bends out along the directions it leaves and arrives in (the game road curve)', () => {
    // A quarter turn: east, then south.
    const points = roadCurve([0, 0], [1, 0], [50, 50], [0, 1])
    const middle = points[Math.floor(points.length / 2)]
    // Bulging outwards (past the chord, towards the corner at [50, 0]).
    expect(middle[0]).toBeGreaterThan(middle[1])
  })
})

describe('routeSpans', () => {
  it('turns a direction pointing back down the route to face along it', () => {
    // The middle node's road was laid the other way.
    const spans = routeSpans([node(0, 0, 1, 0), node(100, 0, -1, 0), node(200, 0, 1, 0)])
    expect(spans).toHaveLength(2)
    // Facing along, the line stays on the straight road (facing back, it would loop).
    for (const span of spans)
      for (const [x, z] of span) {
        expect(z).toBeCloseTo(0)
        expect(x).toBeGreaterThanOrEqual(-1e-9)
        expect(x).toBeLessThanOrEqual(200)
      }
  })

  it('runs on the carriageway driven on: moved right of its way where the host says', () => {
    // A motorway heading east (right is +z), its line the central reservation; the route 6.5 m right.
    const shifts = new Map([
      [0, 6.5],
      [1, 6.5],
    ])
    const [span] = routeSpans([node(0, 0, 1, 0), node(100, 0, 1, 0)], new Map(), shifts)
    for (const [, z] of span) expect(z).toBeCloseTo(6.5)
    // Going the other way (west, right is -z): the node directions are turned along the route.
    const [back] = routeSpans([node(100, 0, 1, 0), node(0, 0, 1, 0)], new Map(), shifts)
    for (const [, z] of back) expect(z).toBeCloseTo(-6.5)
    // Easing from one node's to the next's.
    const [easing] = routeSpans([node(0, 0, 1, 0), node(80, 0, 1, 0)], new Map(), new Map([[1, 4]]))
    expect(easing[0][1]).toBeCloseTo(0)
    expect(easing[easing.length - 1][1]).toBeCloseTo(4)
    expect(easing[Math.floor(easing.length / 2)][1]).toBeCloseTo(2)
  })

  it('has nothing to draw without two nodes', () => {
    expect(routeSpans([])).toEqual([])
    expect(routeSpans([node(0, 0, 1, 0)])).toEqual([])
  })
})

describe('progress', () => {
  const spans = routeSpans([node(0, 0, 1, 0), node(80, 0, 1, 0), node(160, 0, 1, 0), node(240, 0, 1, 0)])

  it('finds the truck on the road, a little off its centre line', () => {
    const progress = progressOf(spans, 1, [30, 3])
    expect(progress?.span).toBe(0)
    expect(progress?.at[0]).toBeCloseTo(30)
    expect(progress?.at[1]).toBeCloseTo(0)
  })

  it('finds the truck past the node the host last reported ahead of it', () => {
    expect(progressOf(spans, 1, [100, 0])?.span).toBe(1)
  })

  it('starts the line where the truck is, and draws the rest after its span', () => {
    const progress = progressOf(spans, 1, [30, 2])!
    const head = headLine(spans, progress)
    expect(head[0][0]).toBeCloseTo(30)
    expect(head.at(-1)).toEqual([80, 0])
    const rest = restLine(spans, progress.span)
    expect(rest[0]).toEqual([80, 0])
    expect(rest.at(-1)).toEqual([240, 0])
    // Each node once: spans share their end points.
    expect(rest.filter(([x]) => x === 160)).toHaveLength(1)
  })

  it('tells the way back from the way there by the way the truck faces (a U-turn round a roundabout)', () => {
    // Out east along the road, round, and back west along the same road.
    const uTurn = routeSpans([
      node(0, 0, 1, 0),
      node(40, 0, 1, 0),
      node(60, -10, 0, -1),
      node(40, 0, -1, 0),
      node(0, 0, -1, 0),
    ])
    // Heading east, the truck is on the way out (span 0), not on the way back lying right on it (span 3).
    expect(progressOf(uTurn, 1, [20, 0], [1, 0])?.span).toBe(0)
    // Heading west, on the way back.
    expect(progressOf(uTurn, 1, [20, 0], [-1, 0])?.span).toBe(3)
  })

  it('has no progress without a route', () => {
    expect(progressOf([], 0, [0, 0])).toBeNull()
  })
})

describe('snapToRoute', () => {
  const spans = routeSpans([node(0, 0, 1, 0), node(80, 0, 1, 0), node(160, 0, 1, 0)])
  const shown = (x: number, z: number) => snapToRoute(progressOf(spans, 1, [x, z])!, [x, z])

  it('shows the truck in the middle of its road, whatever lane it is in', () => {
    // The road runs east; the truck is in a lane 4 m to its side.
    expect(shown(30, 4)[0]).toBeCloseTo(30)
    expect(shown(30, 4)[1]).toBeCloseTo(0)
  })

  it('lets go gradually as the truck leaves the route', () => {
    expect(shown(30, 14)[1]).toBeCloseTo(7)
    expect(shown(30, 30)[1]).toBeCloseTo(30)
  })
})

describe('ways through junctions', () => {
  it('takes the junction’s own way where the host found one, the road curve elsewhere', () => {
    const nodes = [node(0, 0, 1, 0), node(40, 0, 1, 0), node(80, 0, 1, 0)]
    // Round a roundabout between the second and third nodes.
    const round: [number, number][] = [
      [40, 0],
      [60, 20],
      [80, 0],
    ]
    const spans = routeSpans(nodes, new Map([[1, round]]))
    expect(spans[1]).toEqual(round)
    expect(spans[0].at(-1)).toEqual([40, 0])
    for (const [, z] of spans[0]) expect(z).toBeCloseTo(0)
  })
})

describe('approachLine', () => {
  // The game plans from the node ahead: the route starts 200 m up the road (east) from the truck.
  const spans = routeSpans([node(200, 0, 1, 0), node(300, 0, 1, 0), node(400, 50, 0, 1)])

  it('runs from the truck along its road to the route, while it is short of its start', () => {
    const truck: [number, number] = [0, 0]
    const progress = progressOf(spans, 0, truck, [1, 0])
    expect(progress && progress.at).toEqual([200, 0])
    const line = progress && approachLine(spans, progress, truck, [1, 0])
    expect(line?.[0]).toEqual([0, 0])
    expect(line?.at(-1)).toEqual([200, 0])
    for (const [, z] of line ?? []) expect(z).toBeCloseTo(0)
  })

  it('bends round from the way the truck faces', () => {
    // Coming up from the south (heading north, -z), onto the road east.
    const truck: [number, number] = [150, 60]
    const facing: [number, number] = [0.6, -0.8]
    const progress = progressOf(spans, 0, truck, facing)
    const line = progress && approachLine(spans, progress, truck, facing)
    expect(line).not.toBeNull()
    expect(line?.[0]).toEqual(truck)
    const second = line?.[1] ?? [0, 0]
    // Leaving the truck the way it faces.
    expect(second[0] - truck[0]).toBeGreaterThan(0)
    expect(second[1] - truck[1]).toBeLessThan(0)
  })

  it('is no more once the truck is on the route, or turned away from it', () => {
    const on: [number, number] = [250, 2]
    const progress = progressOf(spans, 1, on, [1, 0])
    expect(progress && approachLine(spans, progress, on, [1, 0])).toBeNull()
    const behind: [number, number] = [0, 0]
    const back = progressOf(spans, 0, behind, [-1, 0])
    expect(back && approachLine(spans, back, behind, [-1, 0])).toBeNull()
  })
})

describe('routeAhead', () => {
  // Three spans east along z = 0: 0-100, 100-300, 300-1000 m.
  const spans: [number, number][][] = [
    [
      [0, 0],
      [100, 0],
    ],
    [
      [100, 0],
      [300, 0],
    ],
    [
      [300, 0],
      [1000, 0],
    ],
  ]

  it("takes the route from the truck's span on, as far as asked, cut within a stretch", () => {
    expect(routeAhead(spans, 1, 400)).toEqual([
      [100, 0],
      [300, 0],
      [500, 0],
    ])
  })

  it("stops at the route's end when it's nearer", () => {
    expect(routeAhead(spans, 2, 5000)).toEqual([
      [300, 0],
      [1000, 0],
    ])
  })
})

describe('the route on raised roads', () => {
  // A road rising over x = 0..100 to 8 m drawn (its height in the game 100 m more), and nothing further on.
  const rising: SurfaceAt = (x, _z, near, reach) => {
    if (x < 0 || x > 100) return null
    const game = 100 + x * 0.08
    return Math.abs(game - near) <= reach ? { drawn: x * 0.08, game } : null
  }
  const points = (...xs: number[]): Point[] => xs.map((x) => [x, 0])

  it('finds each point its height, from the nodes the game gives', () => {
    const span = points(0, 25, 50, 75, 100, 125)
    const heights = routeHeights([span], [100, 110], rising)
    expect(span.map((point) => heights.get(point))).toEqual([0, 2, 4, 6, 8, undefined])
  })

  it('takes no road it passes under or over for the one it is on', () => {
    const span = points(0, 50, 100)
    expect(routeHeights([span], [102, 106], rising).size).toBe(3)
    expect(routeHeights([span], [120, 120], rising).size).toBe(0)
  })

  it('carries the height over a point in a gap between two surfaces, not over a stretch off them', () => {
    const gapped: SurfaceAt = (x, z, near, reach) => (x === 50 || x === 300 ? null : rising(x % 100, z, near, reach))
    const short = points(40, 50, 60)
    expect(routeHeights([short], [103, 105], gapped).get(short[1])).toBeCloseTo(4)
    const away: SurfaceAt = (x, z, near, reach) => (x > 20 && x < 80 ? null : rising(x, z, near, reach))
    const long = points(10, 30, 70, 90)
    const heights = routeHeights([long], [101, 107], away)
    expect(heights.get(long[1])).toBeUndefined()
    expect(heights.get(long[2])).toBeUndefined()
  })

  it('cuts the line where it leaves the flat map, each stretch ending where the next starts', () => {
    const line = points(0, 10, 20, 30, 40, 50)
    const high = new Map<Point, number>([
      [line[2], 3],
      [line[3], 4],
    ])
    const { flat, raised } = cutRaised(line, (point) => high.get(point) ?? 0)
    expect(flat).toEqual([
      [line[0], line[1]],
      [line[4], line[5]],
    ])
    expect(raised).toEqual([
      [
        [10, 0, 0],
        [20, 0, 3],
        [30, 0, 4],
        [40, 0, 0],
      ],
    ])
  })

  it('leaves a line with nothing raised whole', () => {
    const line = points(0, 10, 20)
    expect(cutRaised(line, () => 0)).toEqual({ flat: [line], raised: [] })
  })

  it('knows the height between two points', () => {
    const line = points(0, 10)
    const heights = new Map<Point, number>([
      [line[0], 2],
      [line[1], 4],
    ])
    expect(heightOnSpan(line, { span: 0, index: 0, at: [5, 0], distance: 0 }, heights)).toBeCloseTo(3)
  })
})

describe('turnArrowAt', () => {
  it('sits on the line a little into the junction span, pointing the way the route turns', () => {
    // East into the junction at node 1, then the junction path bends south (a right turn).
    const spans: Point[][] = [
      [
        [-100, 0],
        [0, 0],
      ],
      [
        [0, 0],
        [10, 2],
        [16, 10],
        [18, 24],
        [18, 60],
      ],
      [
        [18, 60],
        [18, 160],
      ],
    ]
    const arrow = turnArrowAt(spans, 1)
    expect(arrow).not.toBeNull()
    // On the bending part of the line, past the entry, and pointing mostly south (bearing ~180).
    expect(arrow!.at[0]).toBeGreaterThan(10)
    expect(arrow!.at[1]).toBeGreaterThan(2)
    expect(arrow!.bearing).toBeGreaterThan(135)
    expect(arrow!.bearing).toBeLessThan(225)
  })

  it('points east on a straight eastbound span and caps how far in it sits', () => {
    const spans: Point[][] = [
      [
        [0, 0],
        [400, 0],
      ],
    ]
    const arrow = turnArrowAt(spans, 0)
    expect(arrow!.at).toEqual([45, 0])
    expect(arrow!.bearing).toBeCloseTo(90)
  })

  it('is null past the end of the route', () => {
    expect(
      turnArrowAt(
        [
          [
            [0, 0],
            [10, 0],
          ],
        ],
        1,
      ),
    ).toBeNull()
    expect(turnArrowAt([], 0)).toBeNull()
  })
})

describe('turnArrowPath（貼合地形）', () => {
  const spans: Point[][] = [
    [
      [-100, 0],
      [0, 0],
    ],
    [
      [0, 0],
      [10, 2],
      [16, 10],
      [18, 24],
      [18, 60],
    ],
    [
      [18, 60],
      [18, 160],
    ],
  ]

  it('箭身逐點落在路線折線上，路口前後各約 75 米', () => {
    const path = turnArrowPath(spans, 1)
    expect(path).not.toBeNull()
    // 起點在入路口直路上（z=0），終點在出路口直路上（x=18）。
    expect(path!.line[0][1]).toBeCloseTo(0)
    expect(path!.line[0][0]).toBeCloseTo(-75)
    expect(path!.line[path!.line.length - 1][0]).toBeGreaterThan(17)
    // 每點到路線折線的距離為零（貼路，不抄近路）。
    const flat = spans.flat()
    for (const point of path!.line) {
      let best = Infinity
      for (let i = 1; i < flat.length; i++) {
        const [a, b] = [flat[i - 1], flat[i]]
        const ab: Point = [b[0] - a[0], b[1] - a[1]]
        const len2 = ab[0] ** 2 + ab[1] ** 2
        const t =
          len2 === 0 ? 0 : Math.min(1, Math.max(0, ((point[0] - a[0]) * ab[0] + (point[1] - a[1]) * ab[1]) / len2))
        best = Math.min(best, Math.hypot(point[0] - (a[0] + ab[0] * t), point[1] - (a[1] + ab[1] * t)))
      }
      expect(best).toBeLessThan(0.001)
    }
    // 箭身確實彎折：中段同時有 x、z 變化，不是直線捷徑。
    const mid = path!.line[Math.floor((path!.line.length * 3) / 4)]
    expect(mid[0]).toBeGreaterThan(0)
    expect(mid[1]).toBeGreaterThan(0)
  })

  it('箭頭尖端沿末端切線伸出（向南）', () => {
    const path = turnArrowPath(spans, 1)!
    const end = path.line[path.line.length - 1]
    // 圓角後尖端略收，仍在末端前約 24 米、橫向對正箭身。
    const tipZ = Math.max(...path.head.map((point) => point[1]))
    expect(tipZ).toBeGreaterThan(end[1] + 20)
    expect(tipZ).toBeLessThanOrEqual(end[1] + 24)
    const tip = path.head.reduce((a, b) => (b[1] > a[1] ? b : a))
    expect(Math.abs(tip[0] - end[0])).toBeLessThan(2)
  })

  it('箭頭是 Yu 款式實心大三角：圓角環、頭寬約 60 米、頭深約 40 米', () => {
    const path = turnArrowPath(spans, 1)!
    const end = path.line[path.line.length - 1]
    // 圓角取樣環：三個角各數點，不是尖三點。
    expect(path.head.length).toBeGreaterThan(9)
    const xs = path.head.map((point) => point[0])
    const zs = path.head.map((point) => point[1])
    // 翼寬各 30 米（圓角略收），底邊在末端後 16 米。
    expect(Math.max(...xs) - Math.min(...xs)).toBeGreaterThan(54)
    expect(Math.max(...xs) - Math.min(...xs)).toBeLessThanOrEqual(60)
    expect(Math.min(...zs)).toBeCloseTo(end[1] - 16)
    expect(Math.max(...zs) - Math.min(...zs)).toBeGreaterThan(36)
    expect(Math.max(...zs) - Math.min(...zs)).toBeLessThanOrEqual(40)
  })

  it('scale 放大箭身與箭頭（地圖縮小時保持明顯），仍貼路', () => {
    const big = turnArrowPath(spans, 1, 2)!
    expect(big.line[0][0]).toBeCloseTo(-100)
    const end = big.line[big.line.length - 1]
    expect(Math.max(...big.head.map((point) => point[1]))).toBeGreaterThan(end[1] + 40)
  })

  it('scale 上限 4 倍：再拉遠也不無限放大，尖端伸出 24 米乘 4', () => {
    const capped = turnArrowPath(spans, 1, 10)!
    const end = capped.line[capped.line.length - 1]
    const tipZ = Math.max(...capped.head.map((point) => point[1]))
    expect(tipZ).toBeGreaterThan(end[1] + 80)
    expect(tipZ).toBeLessThanOrEqual(end[1] + 96)
    // 翼寬各 30 米乘 4，頭寬約 240 米（圓角略收）。
    const xs = capped.head.map((point) => point[0])
    expect(Math.max(...xs) - Math.min(...xs)).toBeGreaterThan(216)
    expect(Math.max(...xs) - Math.min(...xs)).toBeLessThanOrEqual(240)
  })

  it('路線太短或節點不存在回傳 null', () => {
    expect(turnArrowPath(spans, 9)).toBeNull()
    expect(
      turnArrowPath(
        [
          [
            [0, 0],
            [5, 0],
          ],
        ],
        0,
      ),
    ).toBeNull()
    expect(turnArrowPath([], 0)).toBeNull()
  })
})
