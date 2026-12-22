/**
 * 主畫面分頁的幾何計算：每頁放多少個應用、每行多高、拖曳放手後停在哪一頁。
 *
 * 一格應用的佔位（頁面像素）：欄寬，以及行高各部分——圖標、圖標下的間距、
 * 標籤內距與標籤行高（對應 home.css）——加上行與行之間的間距；間距最多
 * 縮到 minRowGap，以保住一行。矮螢幕用 compact 那一套（.home-pages.compact）。
 * 標籤行高隨玩家文字大小放大，欄寬以一半速率跟隨；長名稱可佔兩行
 * （2026-10-24 定案）。圖標在任何文字大小下不變：圖標是看的，不是讀的。
 */
export const CELL = { width: 220, icon: 138, gap: 14, labelPadding: 12, labelLine: 34, rowGap: 54, minRowGap: 20 }
export const COMPACT_CELL = { width: 136, icon: 84, gap: 8, labelPadding: 8, labelLine: 24, rowGap: 22, minRowGap: 12 }

type Cell = typeof CELL

/** 標籤最多佔的行數。 */
export const LABEL_LINES = 2

/** 每頁最多行數：寬螢幕車機主畫面是兩行，多出的應用去下一頁
 * （2026-11-11：Smart Dash 較高的區域排了三行，太擠）。 */
export const MOST_ROWS = 2

/** 每頁最多欄數：一行四個，不論螢幕多寬（Yu 2026-12-21：Scania Smart Dash
 * 區域排五個太擠；四個令每個圖標與標籤都有餘裕、一眼看清）。螢幕較窄或
 * 文字較大、放不下四欄時再減少。 */
export const MOST_COLUMNS = 4

/** 把數值夾在 [low, high] 之內。 */
function clamp(value: number, low: number, high: number): number {
  return Math.max(low, Math.min(high, value))
}

/** 一格在指定文字縮放、標籤行數下的高度。 */
export function cellHeight(cell: Cell, textScale: number, lines = 1): number {
  const label = cell.labelLine * lines * textScale
  return Math.ceil(cell.icon + cell.gap + cell.labelPadding + label)
}

/** 一格在指定文字縮放下的寬度（以文字放大的一半速率跟隨）。 */
function cellWidth(cell: Cell, textScale: number): number {
  return cell.width * (1 + (textScale - 1) / 2)
}

/** 高度內放得下多少行單行標籤的格（連行距一起算）。 */
function rowsThatFit(cell: Cell, height: number, textScale: number): number {
  return Math.floor((height + cell.rowGap) / (cellHeight(cell, textScale) + cell.rowGap))
}

/**
 * 寬 width、高 height 的一頁在指定文字縮放（玩家文字大小）下放多少個應用：
 * 欄數以放得下為準、最多四欄（MOST_COLUMNS：完整 16:9 螢幕與 Scania Smart
 * Dash 較寬區域同樣一行四個）；行數以單行標籤放得下為準、最多兩行
 * （MOST_ROWS），欄行皆不少於一；標籤實際行數的安排交給 rowLayout。
 * 全尺寸格在設計文字大小下放不下兩行時用 compact（7 吋 Scania 螢幕、
 * 介面放大：4 x 2）：只看螢幕、不看文字，文字放大不會令圖標變小。
 */
export function pageSize(
  width: number,
  height: number,
  textScale = 1,
): { columns: number; rows: number; compact: boolean } {
  const compact = rowsThatFit(CELL, height, 1) < 2
  const cell = compact ? COMPACT_CELL : CELL
  return {
    columns: clamp(Math.floor(width / cellWidth(cell, textScale)), 1, MOST_COLUMNS),
    rows: clamp(rowsThatFit(cell, height, textScale), 1, MOST_ROWS),
    compact,
  }
}

/** 第 row 行（每頁 count 行、每行 columns 個）中，任何一頁裡最長的標籤行數。 */
function tallestLabelInRow(row: number, count: number, columns: number, lines: readonly number[]): number {
  let most = 1
  for (let start = row * columns; start < lines.length; start += count * columns) {
    for (const name of lines.slice(start, start + columns)) most = Math.max(most, name)
  }
  return most
}

/**
 * 主畫面各頁的行安排：行數（不超過 rows 即 pageSize 放得下的、也不超過應用
 * 實際填滿的）、每行高度（以該行在任何一頁中最長的名稱為準；lines 是每個
 * 應用的標籤行數，按主畫面次序）、行距（寧可縮窄行距也不減一行：兩行名稱
 * 的行，擠進原本放兩行單行名稱的高度）。每頁行安排相同。
 */
export function rowLayout(
  cell: Cell,
  textScale: number,
  height: number,
  columns: number,
  rows: number,
  lines: readonly number[],
): { rows: number; heights: number[]; gap: number } {
  const wanted = Math.max(1, Math.min(rows, Math.ceil(lines.length / columns)))
  for (let count = wanted; ; count--) {
    const heights = Array.from({ length: count }, (_, row) =>
      cellHeight(cell, textScale, Math.min(LABEL_LINES, tallestLabelInRow(row, count, columns, lines))),
    )
    const used = heights.reduce((sum, rowHeight) => sum + rowHeight, 0)
    const room = count > 1 ? (height - used) / (count - 1) : cell.rowGap
    if (count === 1 || room >= cell.minRowGap) {
      return { rows: count, heights, gap: Math.floor(Math.min(cell.rowGap, room)) }
    }
  }
}

/** 把應用按次序切成每頁 perPage 個（沒有應用時一頁空頁）。 */
export function pagesOf<T>(apps: readonly T[], perPage: number): T[][] {
  const step = Math.max(1, perPage)
  const pages: T[][] = []
  for (let at = 0; at < apps.length; at += step) pages.push(apps.slice(at, at + step))
  return pages.length > 0 ? pages : [[]]
}

/** 快速撥動門檻：放手速度（頁面像素/毫秒）達此值且方向與拖曳一致，
 * 不論拖多短都翻頁。 */
export const FLICK_SPEED = 0.35

/** 拖過第一頁或最後一頁時，實際移動距離佔指標移動的比例（有彈性、會彈回）。 */
export const EDGE_GIVE = 0.35

/**
 * 拖曳放手後停在哪一頁：由共 count 頁中的第 page 頁出發，拖過頁寬 width
 * 的一半（offset 為拖曳距離、頁面像素、向左為負即去下一頁），或向該方向
 * 快速撥動（speed 為指標速度、頁面像素/毫秒），便去相鄰一頁；否則停在
 * 原頁。永不越過第一頁與最後一頁。
 */
export function settlePage(page: number, count: number, offset: number, width: number, speed: number): number {
  if (offset === 0) return page
  const onward = offset < 0 ? 1 : -1
  const flicked = Math.abs(speed) >= FLICK_SPEED && Math.sign(speed) === Math.sign(offset)
  const pastHalf = Math.abs(offset) > width / 2
  return clamp(page + (pastHalf || flicked ? onward : 0), 0, count - 1)
}
