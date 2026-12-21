// 地圖重繪節奏的控制。
//
// 主機每秒最多把 60 幀畫面交給遊戲，取的是其時鐘每 1/60 秒當刻最新的一幀。
// 若地圖也剛好每秒畫 60 幀，兩邊相位錯開時遊戲會拿到重複的舊幀，
// 移動看起來便一頓一頓。因此地圖要均勻地畫得比 60 更密：
// 在高速螢幕上每隔固定幀數畫一次，但速率不低於下限，
// 確保主機每次取幀都有新畫面。

/** 地圖每秒最少重繪的次數（不逐幀畫時）。 */
export const LEAST_PACE = 70

/** 量度螢幕幀長時保留最近多少個間隔。 */
const SAMPLE_WINDOW = 32

/** 相鄰兩次地圖重繪之間相隔多少個螢幕幀；幀長以毫秒計。 */
export function framesApart(frameMs: number): number {
  const displayRate = 1000 / frameMs
  return Math.max(1, Math.floor(displayRate / LEAST_PACE))
}

/**
 * 由最近的幀間隔估算螢幕幀長（毫秒，最新在陣列尾）。
 * 取排序後中間一半的平均，藉此忽略偶爾遲到或抖動的幀；
 * 尚無資料時先假設 60 Hz。
 */
export function displayFrameMs(gaps: readonly number[]): number {
  if (gaps.length === 0) return 1000 / 60
  const ordered = [...gaps].sort((a, b) => a - b)
  const from = Math.floor(ordered.length / 4)
  const to = Math.max(Math.ceil((ordered.length * 3) / 4), 1)
  const middle = ordered.slice(from, to)
  return middle.reduce((total, gap) => total + gap, 0) / middle.length
}

/**
 * 現在這一幀是否輪到重繪地圖：距上次重繪已隔足夠幀數便畫。
 * 容許提早半幀，因為幀的到達時間本來就有抖動；長時間停頓後自然立即重繪。
 */
export function mapFrameDue(now: number, last: number, frameMs: number): boolean {
  const waitMs = (framesApart(frameMs) - 0.5) * frameMs
  return now - last >= waitMs
}

/**
 * 追蹤螢幕幀的到達時間：每次 tick 傳入當前時刻，
 * 回傳量度所得的螢幕幀長。
 */
export function displayClock(): { tick(now: number): number } {
  const recentGaps: number[] = []
  let lastTick: number | null = null
  return {
    tick(now: number) {
      if (lastTick !== null && now > lastTick) {
        recentGaps.push(now - lastTick)
        if (recentGaps.length > SAMPLE_WINDOW) recentGaps.shift()
      }
      lastTick = now
      return displayFrameMs(recentGaps)
    },
  }
}
