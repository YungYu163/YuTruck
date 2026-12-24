import { describe, expect, it } from 'vitest'
import {
  activeLaneGuides,
  alongPolyline,
  cropPolyline,
  laneBandLine,
  laneGuideCoversApproach,
  laneGuidesOf,
  laneStackFault,
  polylineLength,
  type LaneGuide,
  type LaneGuideRow,
} from './laneGuide'
import type { Spans } from './route'

const guide = (span: number, maneuverSpan: number, proof: LaneGuide['proof']): LaneGuide => ({
  span,
  maneuverSpan,
  proof,
  bands: [{ fromDelta: 4.5, toDelta: 4.5, preferred: true, dedicated: true }],
})

describe('lane guides', () => {
  it('parses host rows and ignores unknown proof or bad spans', () => {
    expect(
      laneGuidesOf([
        [6, 7, 'matched', [[4.5, 4.5, true, true]]],
        [7, 7, 'prefab', [[0, 0, false, false]]],
        [8, 8, 'guessed', [[0, 0, false, false]]],
        [9, 8, 'matched', [[0, 0, false, false]]],
      ]),
    ).toHaveLength(2)
    // 舊主機不送 lanes：無高亮，箭頭接手。
    expect(laneGuidesOf(undefined)).toEqual([])
  })

  it('shows only the next maneuver group, nothing behind the truck', () => {
    const guides = [guide(2, 4, 'matched'), guide(4, 4, 'prefab'), guide(8, 10, 'matched'), guide(10, 10, 'prefab')]
    expect(activeLaneGuides(guides, 0).map((g) => g.span)).toEqual([2, 4])
    expect(activeLaneGuides(guides, 3).map((g) => g.span)).toEqual([2, 4])
    expect(activeLaneGuides(guides, 5).map((g) => g.span)).toEqual([8, 10])
    expect(activeLaneGuides(guides, 11)).toEqual([])
    expect(activeLaneGuides([], 0)).toEqual([])
  })

  it('arrow stands down only with a matched approach band', () => {
    expect(laneGuideCoversApproach([guide(6, 7, 'matched'), guide(7, 7, 'prefab')], 7)).toBe(true)
    expect(laneGuideCoversApproach([guide(7, 7, 'prefab')], 7)).toBe(false)
    expect(laneGuideCoversApproach([], 7)).toBe(false)
  })

  it('offsets the band centre from the shifted route span', () => {
    // 向北行（-z）的直 span：右偏差 +4.5 即東移 4.5 米（出口側）。
    const spans: Spans = [[[0, 0], [0, -100]]]
    const line = laneBandLine(spans, guide(0, 1, 'matched'), {
      fromDelta: 4.5,
      toDelta: 4.5,
      preferred: true,
      dedicated: true,
    })
    expect(line).toEqual([
      [4.5, 0],
      [4.5, -100],
    ])
    // 英國左出：負偏差向西。
    const uk = laneBandLine(spans, guide(0, 1, 'matched'), {
      fromDelta: -4.5,
      toDelta: -4.5,
      preferred: true,
      dedicated: true,
    })
    expect(uk?.[0]).toEqual([-4.5, 0])
    // prefab 帶偏差為零：沿路線本身。
    expect(
      laneBandLine(spans, guide(0, 0, 'prefab'), { fromDelta: 0, toDelta: 0, preferred: false, dedicated: false }),
    ).toBe(spans[0])
    expect(laneBandLine(spans, guide(5, 6, 'matched'), guide(0, 1, 'matched').bands[0])).toBeNull()
  })

  it('rejects malformed rows: span distance, proof placement, delta and flags', () => {
    const rows = [
      [0, 20, 'matched', [[4.5, 4.5, true, true]]], // 接近段超過回溯上限
      [6, 7, 'prefab', [[0, 0, false, false]]], // prefab 帶不在轉向 span
      [7, 7, 'matched', [[0, 0, false, false]]], // matched 帶不在轉向前
      [6, 7, 'matched', [[99, 4.5, true, true]]], // 偏差不可信
      [6, 7, 'matched', [[4.5, 4.5, 'yes', true]]], // 旗標非布林
      [6, 7, 'matched', []], // 無帶
      [6, 7, 'matched', [[4.5, 4.5, true, true]]],
      [6, 7, 'matched', [[4.5, 4.5, true, true]]], // 重複列去重
    ] as unknown as LaneGuideRow[]
    expect(laneGuidesOf(rows)).toHaveLength(1)
  })

  it('caps the active group at the guidance maneuver, never lighting the next early', () => {
    const guides = [guide(2, 4, 'matched'), guide(8, 10, 'matched'), guide(10, 10, 'prefab')]
    // guidance 下一個 maneuver 在 4：只亮 4 那組。
    expect(activeLaneGuides(guides, 0, 4).map((g) => g.maneuverSpan)).toEqual([4])
    // guidance 下一個 maneuver 是圓環（在 6，無 guide）：不提前亮 10 那組。
    expect(activeLaneGuides(guides, 5, 6)).toEqual([])
    // 無上限時取最早未駛過組（舊行為）。
    expect(activeLaneGuides(guides, 5).map((g) => g.maneuverSpan)).toEqual([10, 10])
  })

  it('crops bands behind the truck and caps the first segment', () => {
    const line: [number, number][] = [
      [0, 0],
      [2000, 0],
    ]
    expect(polylineLength(line)).toBe(2000)
    // 首段上限：只留最後 1200 米（離轉向 1200 米內）。
    expect(cropPolyline(line, 800, 2000)).toEqual([
      [800, 0],
      [2000, 0],
    ])
    // 身後裁剪：貨車在 500 米，只留前方。
    expect(cropPolyline(line, 500, 2000)[0]).toEqual([500, 0])
    expect(cropPolyline(line, 2500, 3000)).toEqual([])
    expect(alongPolyline(line, [500, 3])).toBeCloseTo(500)
    expect(alongPolyline(line, [500, 200])).toBeNull()
  })

  it('detects wrong stacking order only after the grace period', () => {
    expect(laneStackFault({ trafficSeenAt: null, laneSeen: false, now: 99999 })).toBe(false)
    expect(laneStackFault({ trafficSeenAt: 0, laneSeen: false, now: 5000 })).toBe(false)
    expect(laneStackFault({ trafficSeenAt: 0, laneSeen: false, now: 9000 })).toBe(true)
    expect(laneStackFault({ trafficSeenAt: 0, laneSeen: true, now: 9000 })).toBe(false)
  })
})
