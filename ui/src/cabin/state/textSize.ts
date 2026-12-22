// 應用文字大小（設定 › 外觀 › 文字大小）：九級，每級是應用字體的倍率
// （乘上 `--text-scale`）。只放大文字，圖標、封面、按鍵與間距不動。
// 範圍比一般手機闊：駕駛室畫面隔著遊戲看，文字要去到設計稿的兩倍才夠大；
// 下限 0.8 則留給看得較大、較近的平板畫面。
export const TEXT_SIZES = [0.8, 0.9, 1, 1.12, 1.24, 1.35, 1.5, 1.7, 2] as const

/** 起步級別：比設計稿大四分之一。 */
export const DEFAULT_TEXT_SIZE = 4

/** 後來在下方加插的兩級（0.8 與 0.9）：舊存檔的級別要順延這麼多級。 */
export const STEPS_ADDED_BELOW = 2

/** 把存下或傳入的級別收斂成真正存在的一級；不合法就回到預設。 */
export function toTextSize(value: unknown): number {
  const valid =
    typeof value === 'number' && Number.isInteger(value) && value >= 0 && value < TEXT_SIZES.length
  return valid ? value : DEFAULT_TEXT_SIZE
}

/** 某級實際放大文字多少倍。 */
export function textScale(step: number): number {
  return TEXT_SIZES[toTextSize(step)]
}
