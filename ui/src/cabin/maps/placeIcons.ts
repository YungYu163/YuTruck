import type { Appearance } from '../state/appearance'

/**
 * 地圖上地點的圖示（`place` 圖磚圖層：crates/mapdata 的 area.rs），走 Apple 地圖
 * 的路子：類別顏色的圓形徽章配白色圖騰（淺色徽章上改用深色），柔和陰影令它
 * 浮離地圖，旁邊以同一顏色寫名字——有專名用專名（車行品牌、公司、港口），
 * 否則寫它是什麼（遊戲地圖圖例，按玩家語言）。交通與停車改用圓角方形，
 * 如 Apple 那邊：渡輪港、火車站、貨車停車場。圖示在此以 YestPlay 自家的
 * 形狀與字體、按螢幕像素比繪製，地圖首次索取時才畫；外觀改變時重畫
 * （名字顏色隨外觀而變）。
 */

/* ---- 種類與命名 ---- */

export const PLACE_KINDS = [
  'fuel',
  'service',
  'garage',
  'garage-sale',
  'dealer',
  'company',
  'parking',
  'hotel',
  'recruitment',
  'weigh',
  'ferry',
  'train',
  'toll',
  'border',
  'traffic-light',
] as const
export type PlaceKind = (typeof PLACE_KINDS)[number]

/** 地點圖示影像名稱的開頭（style.ts 的 `icon-image`）：`place-<kind>`，
 * 有專名者為 `place-<kind>|<name>`。 */
export const PLACE_ICON_PREFIX = 'place-'
const NAME_JOINER = '|'

/** 一個地點的影像名稱，有專名帶專名。 */
export function placeIconName(kind: PlaceKind, name?: string): string {
  return `${PLACE_ICON_PREFIX}${kind}${name ? `${NAME_JOINER}${name}` : ''}`
}

/** 一個地圖影像名稱若是地點圖示，拆回其種類與專名；不是則回傳 `null`。 */
export function parsePlaceIcon(imageId: string): { kind: PlaceKind; name: string | null } | null {
  if (!imageId.startsWith(PLACE_ICON_PREFIX)) return null
  const remainder = imageId.slice(PLACE_ICON_PREFIX.length)
  const joinerAt = remainder.indexOf(NAME_JOINER)
  const [kindText, placeName] =
    joinerAt < 0 ? [remainder, null] : [remainder.slice(0, joinerAt), remainder.slice(joinerAt + 1)]
  return (PLACE_KINDS as readonly string[]).includes(kindText) ? { kind: kindText as PlaceKind, name: placeName } : null
}

/* ---- 尺寸 ---- */

/** 徽章直徑，以及四周留給陰影的空間（CSS 像素）。 */
export const PLACE_ICON_SIZE = 50
export const SHADOW_ROOM = 3
/** 紅綠燈橫膠囊尺寸（CSS 像素）與含陰影留白的影像尺寸；影像為
 * 78×40、膠囊置中，碰撞盒貼合膠囊形狀（不再是 78×78 正方形
 * 令上下空白也參與避讓、密集路口互相擠掉），style.ts 以中心
 * 錨點令膠囊中心正壓燈柱，中心不因影像變矮而漂移。 */
export const TRAFFIC_LIGHT_WIDTH = 72
export const TRAFFIC_LIGHT_HEIGHT = 34
export const TRAFFIC_LIGHT_SPAN = TRAFFIC_LIGHT_WIDTH + SHADOW_ROOM * 2
export const TRAFFIC_LIGHT_IMAGE_HEIGHT = TRAFFIC_LIGHT_HEIGHT + SHADOW_ROOM * 2
/** 名字：字體大小、與徽章的間距、光暈寬度、一行最寬多少才換行（像素），以及最多行數。 */
const NAME_FONT_PX = 24
const NAME_OFFSET_PX = 6
const NAME_HALO_PX = 4
const NAME_MAX_LINE_PX = 215
const NAME_MAX_LINES = 3

/* ---- 顏色與形狀 ---- */

const BADGE_COLOURS: Record<PlaceKind, string> = {
  // Apple 本家的油站藍。
  fuel: '#3478f6',
  // Apple 把汽車維修畫成灰色。
  service: '#8e8e93',
  // 自家顏色：Apple 沒有玩家車庫這回事，其紫色又已用作酒店。待售車庫是同一個
  // 車庫，改畫外框（見 OUTLINE_KINDS）。
  garage: '#5e5ce6',
  'garage-sale': '#5e5ce6',
  // Apple 的車行金色，圖騰用深色（淺色徽章上白色讀不出）。
  dealer: '#e2b12f',
  // Apple 的棕色。
  company: '#a2845e',
  // Apple 的停車藍，放在方形上：靠形狀與圖騰同油站區分，如 Apple 那邊。
  parking: '#3478f6',
  // Apple 的酒店紫。
  hotel: '#af52de',
  // Apple 的青綠色，再深一分，令名字在淺色地圖上讀得清。
  recruitment: '#1f9fb4',
  // Apple 的橙色：路上要停的一站。
  weigh: '#ff9500',
  // 海藍（比油站藍深）與鐵路石板灰：交通類各有其色。
  ferry: '#1b84b5',
  train: '#55606e',
  // Apple 的綠與紅：付費，與在邊境停下。
  toll: '#2fa84f',
  border: '#e5483e',
  // 紅綠燈徽章用深色底：淺灰底在淺色地圖上幾乎隱形（2026-12-24 Malmö
  // 實機只剩紅燈小點），深底配三色燈點在深淺地圖都一眼可辨。
  'traffic-light': '#2c2c2e',
}

/** 以外框方式繪製的種類：在素色徽章（白色，或深色地圖的灰）上描其顏色外框，
 * 而非填滿——待售車庫，比玩家自己的車庫低調。 */
const OUTLINE_KINDS: ReadonlySet<PlaceKind> = new Set(['garage-sale'])
const OUTLINE_BADGE_FILL: Record<Appearance, string> = { light: '#ffffff', dark: '#2c2c2e' }
const OUTLINE_STROKE_PX = 2.5

/** 畫成圓角方形而非圓形徽章的種類。 */
const SQUARE_BADGE_KINDS: ReadonlySet<PlaceKind> = new Set(['parking', 'ferry', 'train'])
/** 方形徽章的圓角半徑，佔其邊長的比例（Apple 交通方塊的取法）。 */
const SQUARE_CORNER_SHARE = 0.26

/** 圖騰顏色：白色，淺色徽章上改近黑。 */
const DARK_GLYPH_COLOURS: Partial<Record<PlaceKind, string>> = { dealer: '#2a2208' }

/** 名字背後的光暈色，令名字壓在道路上仍讀得清：地圖底色（style.ts）。 */
const NAME_HALO_COLOURS: Record<Appearance, string> = {
  light: 'rgb(244 241 235 / 0.92)',
  dark: 'rgb(55 77 100 / 0.92)',
}

/** 把 `hex`（#rrggbb）朝灰階 `level`（255 白、0 黑）移動 `share` 的路程。 */
export function towards(hex: string, level: number, share: number): string {
  const shiftedChannel = (offset: number) => {
    const channelValue = parseInt(hex.slice(offset, offset + 2), 16)
    return Math.round(channelValue + (level - channelValue) * share)
  }
  return `rgb(${shiftedChannel(1)} ${shiftedChannel(3)} ${shiftedChannel(5)})`
}

/* ---- 名字排版 ---- */

/** 把名字排成不寬於 `width` 的行（以 `measure` 量度），最多 `lines` 行，
 * 詞語保持完整（一個詞本身寬過一行便獨佔一行）。 */
export function wrapName(name: string, measure: (text: string) => number, width: number, lines: number): string[] {
  const wrappedLines: string[] = []
  for (const word of name.split(/\s+/).filter(Boolean)) {
    const currentLine = wrappedLines.at(-1)
    if (currentLine !== undefined && measure(`${currentLine} ${word}`) <= width)
      wrappedLines[wrappedLines.length - 1] = `${currentLine} ${word}`
    else wrappedLines.push(word)
  }
  if (wrappedLines.length <= lines) return wrappedLines
  return [...wrappedLines.slice(0, lines - 1), wrappedLines.slice(lines - 1).join(' ')]
}

/* ---- 繪圖小工具 ---- */

/** 開一張指定像素尺寸的畫布。 */
function makeCanvas(width: number, height: number): HTMLCanvasElement {
  const canvas = document.createElement('canvas')
  canvas.width = width
  canvas.height = height
  return canvas
}

/** 徽章的柔和陰影：落筆前先設定好。 */
function applySoftShadow(pen: CanvasRenderingContext2D) {
  pen.shadowColor = 'rgb(0 0 0 / 0.35)'
  pen.shadowBlur = 3
  pen.shadowOffsetY = 1
}

/** 填一個圓。 */
function fillCircle(pen: CanvasRenderingContext2D, centreX: number, centreY: number, radius: number) {
  pen.beginPath()
  pen.arc(centreX, centreY, radius, 0, Math.PI * 2)
  pen.fill()
}

/** 填一條 Path2D 路徑，可指定填充規則。 */
function fillShape(pen: CanvasRenderingContext2D, shape: Path2D, fillRule?: CanvasFillRule) {
  if (fillRule) pen.fill(shape, fillRule)
  else pen.fill(shape)
}

/** 在圖騰上挖走一塊：挖走處露出底下的徽章。 */
function cutOut(pen: CanvasRenderingContext2D, carve: () => void) {
  pen.save()
  pen.globalCompositeOperation = 'destination-out'
  carve()
  pen.restore()
}

/* ---- 圖騰 ---- */

/** 車庫圖騰：屋形加捲閘門及其橫紋。車庫與待售車庫共用。 */
function paintGarageGlyph(pen: CanvasRenderingContext2D) {
  fillShape(pen, new Path2D('M3 11 12 4l9 7v9.5H3ZM7.5 12.5v8h9v-8Z'), 'evenodd')
  for (const slatY of [13.6, 15.8, 18]) pen.fillRect(7.5, slatY, 9, 1.2)
}

const GLYPH_PAINTERS: Record<PlaceKind, (pen: CanvasRenderingContext2D) => void> = {
  // 油泵：泵身連窗口，立在底座上，油槍喉管沿側面垂下。
  fuel(pen) {
    const pumpBody = new Path2D('M5.5 3h7A1.5 1.5 0 0 1 14 4.5V20H4V4.5A1.5 1.5 0 0 1 5.5 3ZM6.5 5.5v4h5v-4Z')
    fillShape(pen, pumpBody, 'evenodd')
    pen.fillRect(3, 19.5, 12, 1.8)
    pen.lineWidth = 1.7
    pen.lineCap = pen.lineJoin = 'round'
    pen.stroke(new Path2D('M14 9h1.6a1.4 1.4 0 0 1 1.4 1.4v6.1a1.5 1.5 0 0 0 3 0V8.2L17.6 5.6'))
  },
  // 斜放的扳手：手柄，加開口的鉗頭。
  service(pen) {
    pen.lineWidth = 3.4
    pen.lineCap = 'round'
    pen.beginPath()
    pen.moveTo(5.2, 18.8)
    pen.lineTo(13.4, 10.6)
    pen.stroke()
    fillCircle(pen, 15.6, 8.4, 4.6)
    // 鉗口：自鉗頭挖走，朝右上開口。
    cutOut(pen, () => {
      pen.translate(15.6, 8.4)
      pen.rotate(-Math.PI / 4)
      pen.fillRect(-1.8, -6, 3.6, 5.6)
    })
  },
  garage: paintGarageGlyph,
  'garage-sale': paintGarageGlyph,
  // 側面的貨車，朝右行：貨箱、連窗口的駕駛室、輪拱內的兩個車輪。
  dealer(pen) {
    fillShape(pen, new Path2D('M2 6.5h12v10H2ZM15 9.5h3.6a1.5 1.5 0 0 1 1.3.8l1.8 3.3a1.5 1.5 0 0 1 .3.9v2H15Z'))
    cutOut(pen, () => {
      pen.fillRect(16.3, 10.8, 2.4, 2.4) // 窗口
      for (const wheelX of [6, 18]) fillCircle(pen, wheelX, 17.2, 3.1)
    })
    for (const wheelX of [6, 18]) fillCircle(pen, wheelX, 17.2, 2)
  },
  // 廠房：鋸齒屋頂連煙囪，沿牆一排窗口。
  company(pen) {
    fillShape(pen, new Path2D('M3 20.5V10.5l5 3v-3l5 3v-3l5 3V5h3v15.5Z'))
    cutOut(pen, () => {
      for (const windowX of [5.5, 10.5, 15.5]) pen.fillRect(windowX, 15.8, 2.6, 2.2)
    })
  },
  // 粗體 P，字腹鏤空。
  parking(pen) {
    fillShape(
      pen,
      new Path2D('M7 3.5h6.3a5.6 5.6 0 0 1 0 11.2H10.6v5.8H7ZM10.6 6.7v4.8h2.5a2.4 2.4 0 0 0 0-4.8Z'),
      'evenodd',
    )
  },
  // 側面的床：床頭板、連枕頭的床褥、床腳。
  hotel(pen) {
    fillShape(pen, new Path2D('M3 5.5h2.2v8.3H21v5.2h-2.2v-2.4H5.2v2.4H3Z'))
    fillShape(pen, new Path2D('M10.5 9.2h7.8a2.7 2.7 0 0 1 2.7 2.7v.9H10.5Z'))
    fillCircle(pen, 7.6, 10.8, 1.9)
  },
  // 一個人：頭與肩。
  recruitment(pen) {
    fillCircle(pen, 12, 7.8, 3.9)
    fillShape(pen, new Path2D('M4.2 20.5a7.8 7 0 0 1 15.6 0Z'))
  },
  // 砝碼：向下漸寬的身，頂上一個提環。
  weigh(pen) {
    fillShape(
      pen,
      new Path2D('M7.2 10h9.6a1 1 0 0 1 1 .8l2 8.6a1 1 0 0 1-1 1.2H5.2a1 1 0 0 1-1-1.2l2-8.6a1 1 0 0 1 1-.8Z'),
    )
    pen.lineWidth = 2
    pen.beginPath()
    pen.arc(12, 6.4, 2.6, 0, Math.PI * 2)
    pen.stroke()
  },
  // 側面的渡輪：船身、連窗口的甲板室、煙囪。
  ferry(pen) {
    fillShape(pen, new Path2D('M2.5 13.5h19l-2.4 5a1.5 1.5 0 0 1-1.4.9H6.3a1.5 1.5 0 0 1-1.4-.9Z'))
    fillShape(pen, new Path2D('M6.5 9h11v3.5h-11ZM12.5 4.5h3v3.5h-3Z'))
    cutOut(pen, () => {
      for (const windowX of [8, 11, 14]) pen.fillRect(windowX, 10.1, 1.8, 1.4)
    })
  },
  // 收費亭：亭身，與橫過車道的欄杆，欄杆帶間條。
  toll(pen) {
    fillShape(pen, new Path2D('M3.5 6h5v14h-5Z'))
    fillShape(pen, new Path2D('M8.5 9.6h12.2a1.2 1.2 0 0 1 0 2.4H8.5Z'))
    cutOut(pen, () => {
      pen.fillRect(5, 8, 2, 2.6) // 亭的窗口
      for (const stripeX of [11.5, 16]) pen.fillRect(stripeX, 9.6, 2, 2.4)
    })
  },
  // 旗桿上的旗。
  border(pen) {
    pen.fillRect(5, 3.5, 2, 17)
    fillShape(pen, new Path2D('M7 4.5h11.5l-2.6 4 2.6 4H7Z'))
  },
  // 紅綠燈：深色徽章上紅黃綠三點由上而下，燈點放大至小螢幕可辨
  // （只標位置，不代表即時燈色）。
  'traffic-light'(pen) {
    pen.strokeStyle = 'rgb(255 255 255 / 0.35)'
    pen.lineWidth = 1.6
    pen.beginPath()
    pen.roundRect(6.8, 1.8, 10.4, 20.4, 3)
    pen.stroke()
    const lamps: Array<[number, string]> = [
      [6.2, '#ff453a'],
      [12, '#ffd60a'],
      [17.8, '#30d158'],
    ]
    for (const [y, colour] of lamps) {
      pen.fillStyle = colour
      fillCircle(pen, 12, y, 2.9)
    }
  },
  // 正面的火車：車身連擋風玻璃與兩盞燈，站在路軌上。
  train(pen) {
    fillShape(pen, new Path2D('M7 3h10a3 3 0 0 1 3 3v9.5a3 3 0 0 1-3 3H7a3 3 0 0 1-3-3V6a3 3 0 0 1 3-3Z'))
    cutOut(pen, () => {
      fillShape(
        pen,
        new Path2D('M7 5.8h10a.8.8 0 0 1 .8.8v3.6a.8.8 0 0 1-.8.8H7a.8.8 0 0 1-.8-.8V6.6a.8.8 0 0 1 .8-.8Z'),
      )
      for (const lampX of [8.2, 15.8]) fillCircle(pen, lampX, 14.6, 1.3)
    })
    pen.lineWidth = 1.8
    pen.lineCap = 'round'
    pen.beginPath()
    pen.moveTo(8, 19)
    pen.lineTo(6, 21.5)
    pen.moveTo(16, 19)
    pen.lineTo(18, 21.5)
    pen.stroke()
  },
}

/* ---- 徽章、圖騰與名字的繪製 ---- */

interface BadgeGeometry {
  centreX: number
  centreY: number
  radius: number
  outlined: boolean
}

/** 畫徽章本體：其顏色、頂部略淺、柔和陰影、髮絲邊；圓形，或同尺寸的圓角方形。 */
function paintBadge(pen: CanvasRenderingContext2D, kind: PlaceKind, appearance: Appearance, geometry: BadgeGeometry) {
  const { centreX, centreY, radius, outlined } = geometry
  pen.save()
  applySoftShadow(pen)
  const badgeFill = pen.createLinearGradient(0, centreY - radius, 0, centreY + radius)
  badgeFill.addColorStop(0, outlined ? OUTLINE_BADGE_FILL[appearance] : towards(BADGE_COLOURS[kind], 255, 0.18))
  badgeFill.addColorStop(1, outlined ? OUTLINE_BADGE_FILL[appearance] : BADGE_COLOURS[kind])
  pen.fillStyle = badgeFill
  pen.beginPath()
  if (SQUARE_BADGE_KINDS.has(kind)) {
    const side = radius * 2
    pen.roundRect(centreX - radius, centreY - radius, side, side, side * SQUARE_CORNER_SHARE)
  } else {
    pen.arc(centreX, centreY, radius, 0, Math.PI * 2)
  }
  pen.fill()
  pen.restore()
  if (outlined) {
    pen.beginPath()
    pen.arc(centreX, centreY, radius - OUTLINE_STROKE_PX / 2, 0, Math.PI * 2)
    pen.strokeStyle = BADGE_COLOURS[kind]
    pen.lineWidth = OUTLINE_STROKE_PX
  } else {
    pen.strokeStyle = 'rgb(0 0 0 / 0.18)'
    pen.lineWidth = 1
  }
  pen.stroke()
}

/**
 * 紅綠燈專用圖標：深色圓角橫膠囊、紅黃綠三圓橫排（Yu 2026-12-24
 * 指定樣式，自家繪製）。不用圓形徽章加小圖騰——實機教訓是燈點縮到
 * 只剩紅點、更與「禁止駛入」紅圓白槓混淆。膠囊 72×34px、白邊 3px
 * 保證淺色地圖可見，三圓直徑 20px 橫排加左上高光，駕駛縮放一眼
 * 可辨。只標位置，不代表即時燈色。
 */
function paintTrafficLight(pen: CanvasRenderingContext2D, geometry: BadgeGeometry) {
  const { centreX, centreY } = geometry
  const boxX = centreX - TRAFFIC_LIGHT_WIDTH / 2
  const boxY = centreY - TRAFFIC_LIGHT_HEIGHT / 2
  pen.save()
  applySoftShadow(pen)
  pen.fillStyle = '#ffffff'
  pen.beginPath()
  pen.roundRect(boxX, boxY, TRAFFIC_LIGHT_WIDTH, TRAFFIC_LIGHT_HEIGHT, TRAFFIC_LIGHT_HEIGHT / 2)
  pen.fill()
  pen.restore()
  pen.fillStyle = '#1c1c1e'
  pen.beginPath()
  pen.roundRect(
    boxX + 3,
    boxY + 3,
    TRAFFIC_LIGHT_WIDTH - 6,
    TRAFFIC_LIGHT_HEIGHT - 6,
    (TRAFFIC_LIGHT_HEIGHT - 6) / 2,
  )
  pen.fill()
  const lamps: Array<[number, string]> = [
    [-22, '#ff3b30'],
    [0, '#ffd60a'],
    [22, '#30d158'],
  ]
  for (const [offsetX, colour] of lamps) {
    pen.fillStyle = colour
    fillCircle(pen, centreX + offsetX, centreY, 10)
    // 左上高光：小橢圓白光，令三圓有玻璃質感而非平面色點。
    pen.save()
    pen.translate(centreX + offsetX - 3.6, centreY - 4.2)
    pen.rotate(-0.6)
    pen.fillStyle = 'rgb(255 255 255 / 0.55)'
    pen.beginPath()
    pen.ellipse(0, 0, 3.4, 1.9, 0, 0, Math.PI * 2)
    pen.fill()
    pen.restore()
  }
}

/** 畫圖騰：在徽章中心一幅 24 單位格網上，先分開畫再貼上，令它挖走自身的
 * 部分（扳手鉗口、貨車輪拱）露出底下的徽章。 */
function paintGlyph(
  pen: CanvasRenderingContext2D,
  canvas: HTMLCanvasElement,
  kind: PlaceKind,
  pixelRatio: number,
  geometry: BadgeGeometry,
) {
  const glyphCanvas = makeCanvas(canvas.width, canvas.height)
  const glyphPen = glyphCanvas.getContext('2d')
  if (!glyphPen) return
  const glyphScale = (PLACE_ICON_SIZE * 0.62) / 24
  glyphPen.scale(pixelRatio, pixelRatio)
  glyphPen.translate(geometry.centreX - 12 * glyphScale, geometry.centreY - 12 * glyphScale)
  glyphPen.scale(glyphScale, glyphScale)
  glyphPen.fillStyle = glyphPen.strokeStyle = geometry.outlined
    ? BADGE_COLOURS[kind]
    : (DARK_GLYPH_COLOURS[kind] ?? '#fff')
  GLYPH_PAINTERS[kind](glyphPen)
  pen.save()
  pen.setTransform(1, 0, 0, 1, 0, 0)
  pen.drawImage(glyphCanvas, 0, 0)
  pen.restore()
}

/** 畫名字：用徽章的顏色，深色地圖上調淺、淺色地圖上調深，襯光暈。 */
function paintName(
  pen: CanvasRenderingContext2D,
  kind: PlaceKind,
  appearance: Appearance,
  font: string,
  lines: string[],
  lineHeight: number,
  badgeSpan: number,
  centreY: number,
) {
  pen.font = font
  pen.textBaseline = 'middle'
  pen.lineJoin = 'round'
  pen.lineWidth = NAME_HALO_PX * 2
  pen.strokeStyle = NAME_HALO_COLOURS[appearance]
  pen.fillStyle = appearance === 'dark' ? towards(BADGE_COLOURS[kind], 255, 0.3) : towards(BADGE_COLOURS[kind], 0, 0.45)
  const nameX = badgeSpan + NAME_OFFSET_PX
  lines.forEach((line, lineIndex) => {
    const lineY = centreY + (lineIndex - (lines.length - 1) / 2) * lineHeight
    pen.strokeText(line, nameX, lineY)
    pen.fillText(line, nameX, lineY)
  })
}

/** 一個地點圖示的像素，供 `map.addImage(…, { pixelRatio })`。徽章中心離影像
 * 左邊 `SHADOW_ROOM + PLACE_ICON_SIZE / 2`，垂直居中。名字按玩家的文字大小
 * （`textScale`，state/textSize.ts），徽章維持原樣。 */
export function drawPlaceIcon(
  kind: PlaceKind,
  name: string | null,
  appearance: Appearance,
  pixelRatio: number,
  fontFamily: string,
  textScale = 1,
): { width: number; height: number; data: Uint8Array } {
  const badgeSpan = kind === 'traffic-light' ? TRAFFIC_LIGHT_SPAN : PLACE_ICON_SIZE + SHADOW_ROOM * 2
  const nameSize = NAME_FONT_PX * textScale
  const font = `600 ${nameSize}px ${fontFamily}`
  const measuringPen = document.createElement('canvas').getContext('2d')
  if (measuringPen) measuringPen.font = font
  const measure = (text: string) => measuringPen?.measureText(text).width ?? text.length * nameSize * 0.55
  // 名字按其實際寬度排版，令它不論文字大小都保持同一分行。
  const lines = name ? wrapName(name, measure, NAME_MAX_LINE_PX * textScale, NAME_MAX_LINES) : []
  const lineHeight = nameSize * 1.15
  const textWidth = Math.max(0, ...lines.map(measure))
  const width = Math.ceil(lines.length ? badgeSpan + NAME_OFFSET_PX + textWidth + NAME_HALO_PX : badgeSpan)
  // 紅綠燈無名字時影像高貼合膠囊（78×40）；有名字（不應發生）
  // 才按名字行高撐開。其餘徽章維持正方形影像。
  const height = Math.ceil(
    kind === 'traffic-light' && lines.length === 0
      ? TRAFFIC_LIGHT_IMAGE_HEIGHT
      : Math.max(badgeSpan, lines.length * lineHeight + NAME_HALO_PX * 2),
  )

  const canvas = makeCanvas(Math.ceil(width * pixelRatio), Math.ceil(height * pixelRatio))
  const pen = canvas.getContext('2d')
  const empty = { width: canvas.width, height: canvas.height, data: new Uint8Array(canvas.width * canvas.height * 4) }
  if (!pen) return empty
  pen.scale(pixelRatio, pixelRatio)
  const geometry: BadgeGeometry = {
    centreX: badgeSpan / 2,
    centreY: height / 2,
    radius: PLACE_ICON_SIZE / 2 - 1,
    outlined: OUTLINE_KINDS.has(kind),
  }

  if (kind === 'traffic-light') {
    paintTrafficLight(pen, geometry)
  } else {
    paintBadge(pen, kind, appearance, geometry)
    paintGlyph(pen, canvas, kind, pixelRatio, geometry)
  }
  if (lines.length) paintName(pen, kind, appearance, font, lines, lineHeight, badgeSpan, geometry.centreY)

  const pixels = pen.getImageData(0, 0, canvas.width, canvas.height)
  return { width: canvas.width, height: canvas.height, data: new Uint8Array(pixels.data.buffer) }
}

/* ---- 禁止駛入標誌 ---- */

/** 禁止駛入標誌的影像名稱（style.ts）。 */
export const NO_ENTRY_ICON = 'no-entry'
/** 其直徑（CSS 像素）。 */
const NO_ENTRY_DIAMETER = 30

/** 禁止駛入標誌的像素，供 `map.addImage(…, { pixelRatio })`：路牌的紅盤白槓，
 * 白邊令它在任何道路上都讀得清，襯徽章的柔和陰影。 */
export function drawNoEntry(pixelRatio: number): { width: number; height: number; data: Uint8Array } {
  const side = Math.ceil((NO_ENTRY_DIAMETER + SHADOW_ROOM * 2) * pixelRatio)
  const canvas = makeCanvas(side, side)
  const pen = canvas.getContext('2d')
  if (!pen) return { width: side, height: side, data: new Uint8Array(side * side * 4) }
  pen.scale(pixelRatio, pixelRatio)
  const centre = side / pixelRatio / 2
  const paintDisc = (discRadius: number) => fillCircle(pen, centre, centre, discRadius)
  pen.save()
  applySoftShadow(pen)
  pen.fillStyle = '#fff'
  paintDisc(NO_ENTRY_DIAMETER / 2)
  pen.restore()
  pen.fillStyle = BADGE_COLOURS.border
  paintDisc(NO_ENTRY_DIAMETER / 2 - 2)
  pen.fillStyle = '#fff'
  const [barWidth, barHeight] = [NO_ENTRY_DIAMETER * 0.56, NO_ENTRY_DIAMETER * 0.17]
  pen.beginPath()
  pen.roundRect(centre - barWidth / 2, centre - barHeight / 2, barWidth, barHeight, 1.5)
  pen.fill()
  const pixels = pen.getImageData(0, 0, side, side)
  return { width: side, height: side, data: new Uint8Array(pixels.data.buffer) }
}
