// 沿路線計算下一個停靠點的距離與所需時間。

/** 下一個停靠點：距離以遊戲地圖的米計，時間以遊戲時鐘的分鐘計。 */
export interface NextStop {
  distance: number
  minutes: number
}

/**
 * 在停靠點清單中找貨車前方最近的一個。
 *
 * `stops` 為各停靠點在路線節點陣列中的索引（遞增），`distances` 為每個
 * 節點距離終點尚餘的距離，`next` 為貨車前方下一個節點的索引，`left` 與
 * `seconds` 則是遊戲給出的全程尚餘距離與秒數。遊戲只提供全程時間，
 * 故停靠點的時間按距離比例分攤。前方沒有停靠點時回傳 `null`。
 */
export function nextStop(
  stops: readonly number[],
  distances: readonly number[],
  next: number,
  left: number,
  seconds: number,
): NextStop | null {
  if (left <= 0) return null
  for (const stop of stops) {
    if (stop < next) continue
    // 停靠點距終點的尚餘距離若缺失，視作與終點同距，該點便不會被選中。
    const remainingAtStop = distances[stop] ?? left
    const distance = left - remainingAtStop
    if (distance <= 0) continue
    return { distance, minutes: ((seconds / 60) * distance) / left }
  }
  return null
}
