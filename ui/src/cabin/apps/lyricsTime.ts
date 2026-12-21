import type { Lyrics } from '../../shared/host'

// 歌詞行提前亮起的秒數：眼睛先讀到，聲音隨後跟上。
const LEAD_SECONDS = 0.25

/** 播放位置（秒）所唱到的一行：最後一行已開始的；第一行未到回 -1。 */
export function lineAt(lines: Lyrics['lines'], position: number): number {
  const horizon = position + LEAD_SECONDS
  // 二分搜尋上界：找出第一行開始時間晚於 horizon 的位置，前一行即答案。
  let lo = 0
  let hi = lines.length
  while (lo < hi) {
    const mid = (lo + hi) >> 1
    if (lines[mid].start <= horizon) lo = mid + 1
    else hi = mid
  }
  return lo - 1
}

// 預覽用的自家歌詞：冷鏈公路夜行，四行一段，循環唱下去。
const PREVIEW_VERSES: readonly (readonly string[])[] = [
  [
    'Reefer humming through the frozen night',
    'Minus twenty holding steady and right',
    'White lines rolling under sodium light',
    'Cold chain rolling till the morning bright',
  ],
  [
    'Check the gauge at every border town',
    'Keep the seal tight, never let it down',
    'Diesel heartbeat in a steady sound',
    'Frozen cargo, northward bound',
  ],
  [
    'Pre-cool done before the loading bay',
    'Dock doors open at the break of day',
    'Every degree earns its honest pay',
    'Cold and steady all the highway way',
  ],
]

/** 預覽歌詞：8 秒起唱，每行唱 4 秒、行距 4.5 秒，段與段之間隔 8 秒，
 *  每四行一段，一直排到 300 秒為止，節奏與真同步歌詞相同。 */
export function previewLyrics(colors?: Lyrics['colors'], provider?: string): Lyrics {
  const lines: Lyrics['lines'] = []
  let at = 8
  for (let n = 0; at < 300; n += 1) {
    const verse = PREVIEW_VERSES[Math.floor(n / 4) % PREVIEW_VERSES.length]
    const line: Lyrics['lines'][number] = { start: at, end: at + 4, text: verse[n % 4] }
    if (n > 0 && n % 4 === 0) line.stanza = true
    lines.push(line)
    at += n % 4 === 3 ? 8 : 4.5
  }
  return {
    synced: true,
    lines,
    writers: ['YestPlay'],
    ...(colors ? { colors } : {}),
    ...(provider ? { provider } : {}),
  }
}
