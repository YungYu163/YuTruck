import type { FilterSpecification } from 'maplibre-gl'

// 地圖上的立體建築，以及貨車駛入遮棚下方時把該遮棚藏起的處理，
// 以免邊境站或加油站的頂棚蓋住貨車本身。

/** 圖磚資料中的一個遮棚：編號與其輪廓（多個 [經度, 緯度] 環）。 */
export interface Canopy {
  id: number
  rings: [number, number][][]
}

/** 射線法判斷一點是否落在多邊形環內（奇偶規則）。 */
function pointInRing(ring: readonly [number, number][], point: [number, number]): boolean {
  const [px, py] = point
  let crossings = 0
  for (let i = 0; i < ring.length; i++) {
    const [x1, y1] = ring[i]
    const [x2, y2] = ring[(i + 1) % ring.length]
    // 只看跨越水平射線高度的邊，再比較交點在點的左或右。
    if (y1 > py === y2 > py) continue
    const crossX = x1 + ((py - y1) * (x2 - x1)) / (y2 - y1)
    if (px < crossX) crossings++
  }
  return crossings % 2 === 1
}

/**
 * 找出正蓋在該點上方的遮棚編號。
 * 同一遮棚可能出現在多塊圖磚中，故去重後由小至大排序。
 */
export function canopiesOver(canopies: readonly Canopy[], point: [number, number]): number[] {
  const found = new Set<number>()
  for (const canopy of canopies) {
    if (canopy.rings.some((ring) => pointInRing(ring, point))) found.add(canopy.id)
  }
  return [...found].sort((a, b) => a - b)
}

/**
 * 建築圖層的過濾條件：顯示全部建築，唯獨排除要藏起的遮棚；
 * 沒有要藏的便回傳 `null`，表示不設過濾。
 */
export function buildingFilter(hidden: readonly number[]): FilterSpecification | null {
  if (hidden.length === 0) return null
  return ['!', ['in', ['get', 'id'], ['literal', [...hidden]]]]
}
