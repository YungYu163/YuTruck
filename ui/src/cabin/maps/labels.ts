// 地名標籤的取捨與雙行顯示規則。

/** 螢幕上一個地名的佔位範圍：中心座標與寬高，單位皆為像素。 */
export interface LabelBox {
  x: number
  y: number
  width: number
  height: number
}

/** 兩個標籤在加上間距後是否相碰；任一方向分得開便不算重疊。 */
function collides(a: LabelBox, b: LabelBox, padding: number): boolean {
  const reachX = (a.width + b.width) / 2 + padding
  const reachY = (a.height + b.height) / 2 + padding
  return Math.abs(a.x - b.x) < reachX && Math.abs(a.y - b.y) < reachY
}

/**
 * 按重要性次序逐個考慮地名（陣列已排好，`null` 表示不在畫面內）：
 * 與已保留者不相碰的才顯示，回傳顯示者的索引集合。
 */
export function placeLabels(boxes: readonly (LabelBox | null)[], padding: number): Set<number> {
  const accepted: LabelBox[] = []
  const visible = new Set<number>()
  for (let index = 0; index < boxes.length; index++) {
    const candidate = boxes[index]
    if (candidate == null) continue
    if (accepted.some((placed) => collides(candidate, placed, padding))) continue
    accepted.push(candidate)
    visible.add(index)
  }
  return visible
}

// 需要分辨的書寫系統；中日韓文字合併看待，其餘字母歸入 other。
const SCRIPT_TESTS: ReadonlyArray<readonly [RegExp, string]> = [
  [/\p{Script=Latin}/u, 'latin'],
  [/\p{Script=Greek}/u, 'greek'],
  [/\p{Script=Cyrillic}/u, 'cyrillic'],
  [/\p{Script=Georgian}/u, 'georgian'],
  [/[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}]/u, 'cjk'],
]

const ANY_LETTER = /\p{L}/u

/** 以名稱中第一個字母判斷書寫系統；沒有字母時回傳 `none`。 */
export function scriptOf(text: string): string {
  for (const char of text) {
    const hit = SCRIPT_TESTS.find(([pattern]) => pattern.test(char))
    if (hit) return hit[1]
    if (ANY_LETTER.test(char)) return 'other'
  }
  return 'none'
}

/**
 * 決定標籤的兩行內容：沒有玩家語言版本時只顯示原名；兩者書寫系統相同
 * 只顯示玩家版本；系統不同時原名在上（與當地路牌一致），玩家版本在下。
 */
export function labelLines(name: string, localized?: string): { first: string; second: string | null } {
  if (!localized) return { first: name, second: null }
  return scriptOf(name) === scriptOf(localized)
    ? { first: localized, second: null }
    : { first: name, second: localized }
}
