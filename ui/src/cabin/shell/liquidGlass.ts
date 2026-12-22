// 液態玻璃的透鏡、進場與觸摸光效（材質本身的樣式在 liquidGlass.css）。
//
// 核心想法：玻璃不是單純模糊背後畫面，而是像真實玻璃般折射光線。
// 邊緣的斜面把背後影像向內（系統玻璃則向外）拉移，邊緣同時依背後
// 顏色提亮或壓暗，系統玻璃還會依背後明暗自動加一層 veil 適應。
// 玻璃的「在場程度」由 --lg-arrival（0 至 1）表示，透鏡彎曲、邊緣光
// 與適應層都跟隨它縮放，進場與離場因此是逐漸成形而非淡入淡出。
//
// 實作上，每塊玻璃有一組 SVG 濾鏡：位移圖（紅、綠通道存 x／y 位移，
// 藍通道存邊緣光）以四角加四邊細條拼成，避免整塊大圖每幀送往合成器；
// 相同尺寸的玻璃共用同一份位移圖。尺寸變動期間先撤下透鏡，
// 待尺寸穩定後才重建，避免逐幀重算。

// ---------------------------------------------------------------------------
// 透鏡幾何：斜面形狀、折射位移、邊緣距離與邊緣光
// ---------------------------------------------------------------------------

/** 玻璃的折射率。 */
const REFRACTIVE_INDEX = 1.5

/** 一塊玻璃的斜面尺寸：邊緣斜面寬度，以及斜面接平坦中央處的玻璃高度（像素）。 */
export interface Lens {
  bezel: number
  thick: number
}

/** 短邊達此長度（像素，版面尺寸）者視為較厚的材質（lg-large）。 */
const LARGE_MIN = 100

/** 玻璃高度對斜面寬度的比例。 */
const HEIGHT_RATIO = 1.43

/** 斜面佔短邊的比例，及其寬度上限：一般玻璃與較厚材質各一。 */
const RIM_SHARE = 0.27
const RIM_MAX = 28
const RIM_MAX_LARGE = 36

function clampUnit(value: number): number {
  return Math.min(1, Math.max(0, value))
}

/**
 * 寬高與圓角半徑給定時，玻璃的透鏡尺寸：
 * 斜面取短邊的一個比例，但不超過上限、不超過圓角（過了圓角兩邊的
 * 彎曲會相交成摺痕）、也不超過短邊一半；較大的玻璃較厚。
 */
export function lensFor(width: number, height: number, radius: number): Lens {
  const shortSide = Math.min(width, height)
  const cap = shortSide >= LARGE_MIN ? RIM_MAX_LARGE : RIM_MAX
  const bezel = Math.max(2, Math.min(shortSide * RIM_SHARE, cap, Math.max(radius, 8), shortSide / 2))
  return { bezel, thick: bezel * HEIGHT_RATIO }
}

/**
 * 斜面表面形狀（凸起的超橢圓）：t 為橫越斜面的位置
 * （0 在邊緣、1 在平坦中央），回傳該處高度佔玻璃總高度的比例。
 * 邊緣陡峭，接近中央時趨於水平。
 */
export function surface(t: number): number {
  const s = clampUnit(t)
  return (1 - (1 - s) ** 4) ** 0.25
}

/**
 * 斜面上 t 處看到的背後影像向內偏移多少像素：
 * 垂直射入的光線在表面按斜率折射一次（Snell 定律），
 * 再穿過該處下方的玻璃落到背後畫面。
 */
export function shiftAt(t: number, lens: Lens): number {
  const step = 1e-3
  const from = Math.max(0, t - step)
  const to = Math.min(1, t + step)
  const slope = ((surface(to) - surface(from)) / (to - from)) * (lens.thick / lens.bezel)
  const incidence = Math.atan(slope)
  const refracted = Math.asin(Math.sin(incidence) / REFRACTIVE_INDEX)
  return lens.thick * surface(t) * Math.tan(incidence - refracted)
}

/** 橫越斜面取樣的一組位移（由邊緣向內），以及其中最大者。 */
export function profile(lens: Lens, samples = 128): { shifts: Float32Array; most: number } {
  const shifts = new Float32Array(samples)
  let most = 0
  for (let i = 0; i < samples; i++) {
    shifts[i] = shiftAt((i + 0.5) / samples, lens)
    if (shifts[i] > most) most = shifts[i]
  }
  return { shifts, most }
}

/** 系統玻璃（lg-system）向邊緣外取樣的最遠距離（像素）。 */
export const OUT = 14

/**
 * 系統玻璃斜面上 t 處向外取樣的距離：
 * 邊緣處最遠（OUT），到斜面接中央處平滑收至零，避免出現摺疊或接縫。
 */
export function drawnIn(t: number): number {
  const s = clampUnit(t)
  return OUT * (1 - s) ** 2
}

/**
 * 圓角矩形內一點距邊緣的距離，以及該處向外的法線方向。
 * 圓角區的法線沿圓心方向，直邊區則垂直於該邊。
 */
export function edgeOf(x: number, y: number, width: number, height: number, radius: number) {
  const r = Math.min(radius, width / 2, height / 2)
  const cx = Math.abs(x - width / 2) - (width / 2 - r)
  const cy = Math.abs(y - height / 2) - (height / 2 - r)
  const sx = x < width / 2 ? -1 : 1
  const sy = y < height / 2 ? -1 : 1
  if (cx > 0 && cy > 0) {
    const length = Math.hypot(cx, cy) || 1
    return { distance: r - length, nx: (sx * cx) / length, ny: (sy * cy) / length }
  }
  const toSide = width / 2 - Math.abs(x - width / 2)
  const toEnd = height / 2 - Math.abs(y - height / 2)
  return toSide < toEnd ? { distance: toSide, nx: sx, ny: 0 } : { distance: toEnd, nx: 0, ny: sy }
}

/** 光源方向：由左上方照來。 */
const LIGHT_DIR = { x: -Math.SQRT1_2, y: -Math.SQRT1_2 }

/** 邊緣光向內消退的距離（像素）、任何朝向都有的基礎份額、背光面回光的相對強度。 */
const LIGHT_REACH = 1.3
const LIGHT_BASE = 0.3
const LIGHT_RETURN = 0.8

/** 邊緣陰影向內消退的距離（像素）。 */
const SHADE_REACH = 2.6

/**
 * 距邊緣 distance、法線為 (nx, ny) 處的邊緣光：
 * 1 為最亮、-1 為最暗（僅 shaded 的控件有陰影）、0 為無。
 * 朝向光源與其正對面最亮，兩側弧段則轉為陰影。
 */
export function rimLight(distance: number, nx: number, ny: number, shaded: boolean): number {
  const facing = nx * LIGHT_DIR.x + ny * LIGHT_DIR.y
  const lobe = Math.abs(facing) ** 1.5 * (facing > 0 ? 1 : LIGHT_RETURN)
  const light = (LIGHT_BASE + (1 - LIGHT_BASE) * lobe) * Math.exp(-((distance / LIGHT_REACH) ** 2))
  if (!shaded) return light
  const across = Math.abs(nx * LIGHT_DIR.y - ny * LIGHT_DIR.x)
  const shade = across ** 3 * Math.exp(-((distance / SHADE_REACH) ** 2))
  return Math.max(-1, Math.min(1, light - shade))
}

// ---------------------------------------------------------------------------
// 位移圖：以小塊拼成的 PNG，相同尺寸共用並快取
// ---------------------------------------------------------------------------

/** 位移圖的一塊：PNG 位址與它在玻璃上的位置、尺寸（版面像素，拉伸填滿）。 */
interface Tile {
  href: string
  x: number
  y: number
  width: number
  height: number
}

/** 一塊玻璃的位移圖（四角加四邊細條，中央平坦）與把位移還原成像素的倍率。 */
interface LensMap {
  tiles: Tile[]
  scale: number
}

const mapCache = new Map<string, LensMap>()
const MAP_CACHE_LIMIT = 64

type Rgb = [number, number, number]
const NEUTRAL: Rgb = [128, 128, 128]

interface MapSpec {
  width: number
  height: number
  radius: number
  shaded: boolean
  out: number
  lens: Lens
  shifts: Float32Array
  most: number
  reach: number
}

/** 斜面上某點沿法線的取樣偏移：系統玻璃向外取、一般玻璃向內取。 */
function bendAlong(spec: MapSpec, distance: number): number {
  if (distance >= spec.lens.bezel) return 0
  if (spec.out > 0) {
    // 向外取樣；超出邊緣的部分改以邊緣內側鏡像位置代替
    // （backdrop filter 拿不到元素框外的畫面，而框內貼邊處的桌布
    // 與框外延續的桌布幾乎是同一幅圖）。
    return distance - Math.abs(distance - drawnIn(distance / spec.lens.bezel))
  }
  const index = Math.min(
    spec.shifts.length - 1,
    Math.floor((distance / spec.lens.bezel) * spec.shifts.length),
  )
  return -spec.shifts[index]
}

/** 玻璃上一點的位移圖像素：紅、綠為 x／y 位移，藍為邊緣光（128 為中性）。 */
function pixelAt(spec: MapSpec, x: number, y: number): Rgb {
  const edge = edgeOf(x, y, spec.width, spec.height, spec.radius)
  if (edge.distance >= spec.reach || edge.distance < 0) return NEUTRAL
  const along = bendAlong(spec, edge.distance)
  return [
    Math.round(128 + (127 * along * edge.nx) / spec.most),
    Math.round(128 + (127 * along * edge.ny) / spec.most),
    Math.round(128 + 127 * rimLight(edge.distance, edge.nx, edge.ny, spec.shaded)),
  ]
}

/** 把玻璃上 x, y 起 w × h 的區域，繪成 across × down 像素的一塊圖。 */
function renderTile(
  spec: MapSpec,
  x: number,
  y: number,
  w: number,
  h: number,
  across: number,
  down: number,
): Tile {
  const canvas = document.createElement('canvas')
  canvas.width = across
  canvas.height = down
  const context = canvas.getContext('2d')!
  const image = context.createImageData(across, down)
  for (let j = 0; j < down; j++) {
    for (let i = 0; i < across; i++) {
      const [red, green, blue] = pixelAt(spec, x + ((i + 0.5) * w) / across, y + ((j + 0.5) * h) / down)
      image.data.set([red, green, blue, 255], (j * across + i) * 4)
    }
  }
  context.putImageData(image, 0, 0)
  return { href: canvas.toDataURL('image/png'), x, y, width: w, height: h }
}

/** 四角方塊加四邊細條的拼法：直邊沿途相同，故用一像素厚的條拉伸。 */
function tileLayout(spec: MapSpec, detail: number): Tile[] {
  const { width, height } = spec
  const round = Math.min(spec.radius, width / 2, height / 2)
  const corner = Math.max(1, Math.min(Math.ceil(Math.max(round, spec.reach)) + 1, Math.floor(Math.min(width, height) / 2)))
  const fine = Math.max(1, Math.round(corner * detail))
  const tiles = [
    renderTile(spec, 0, 0, corner, corner, fine, fine),
    renderTile(spec, width - corner, 0, corner, corner, fine, fine),
    renderTile(spec, 0, height - corner, corner, corner, fine, fine),
    renderTile(spec, width - corner, height - corner, corner, corner, fine, fine),
  ]
  const betweenX = width - 2 * corner
  const betweenY = height - 2 * corner
  if (betweenX > 0) {
    tiles.push(renderTile(spec, corner, 0, betweenX, corner, 1, fine))
    tiles.push(renderTile(spec, corner, height - corner, betweenX, corner, 1, fine))
  }
  if (betweenY > 0) {
    tiles.push(renderTile(spec, 0, corner, corner, betweenY, fine, 1))
    tiles.push(renderTile(spec, width - corner, corner, corner, betweenY, fine, 1))
  }
  return tiles
}

/**
 * 寬高與圓角給定時的位移圖；`detail` 為每版面像素的圖像素數
 * （介面放大時邊緣光仍銳利），`out` 大於零時邊緣向外取樣該距離。
 * 結果按尺寸快取，相同尺寸的玻璃共用。
 */
export function lensMap(
  width: number,
  height: number,
  radius: number,
  shaded: boolean,
  detail = 1,
  out = 0,
): LensMap {
  const key = `${width}x${height}r${radius.toFixed(1)}${shaded ? 's' : ''}o${out}@${detail.toFixed(2)}`
  const cached = mapCache.get(key)
  if (cached) return cached
  const lens = lensFor(width, height, radius)
  const { shifts, most: mostIn } = profile(lens)
  const spec: MapSpec = {
    width,
    height,
    radius,
    shaded,
    out,
    lens,
    shifts,
    most: out > 0 ? out : mostIn,
    reach: Math.max(lens.bezel, SHADE_REACH * 2.5),
  }
  const made: LensMap = { tiles: tileLayout(spec, detail), scale: spec.most * 2 }
  if (mapCache.size >= MAP_CACHE_LIMIT) mapCache.delete(mapCache.keys().next().value!)
  mapCache.set(key, made)
  return made
}

// ---------------------------------------------------------------------------
// 每塊玻璃的濾鏡狀態與繪製
// ---------------------------------------------------------------------------

const SVG_NS = 'http://www.w3.org/2000/svg'
let svgHolder: SVGSVGElement | null = null
let filterCounter = 0
let groupFilter: SVGFilterElement | null = null

/** 一塊玻璃已建立的濾鏡及其動態狀態。 */
interface GlassState {
  filterId: string
  sizeKey: string
  filter: SVGFilterElement
  bendNode: SVGFEDisplacementMapElement | null
  fullScale: number
  returnFrame: number
  settleTimer: number
  /** 全在場時邊緣光與陰影的強度。 */
  rim: { gain: number; shade: number }
  /** 適應層的濃度表；不適應背後明暗時為 null。 */
  adaptTable: number[] | null
  /** 目前在場程度、跟隨其變化的影格（0 表示未跟隨）、尺寸變更後透鏡回來的進度。 */
  presence: number
  followFrame: number
  returnShare: number
  /** 側邊欄專用：其版面尺寸與繪製縮放，供轉場群組副本使用；其他玻璃為 null。 */
  groupBox: { width: number; height: number; zoom: number } | null
}

const glassStates = new WeakMap<HTMLElement, GlassState>()

/** 讀取樣式中某個數值型 CSS 變數；缺失或無法解析時為 0。 */
function styledNumber(style: CSSStyleDeclaration, name: string): number {
  return parseFloat(style.getPropertyValue(name)) || 0
}

/**
 * 解析計算後的顏色字串（如 rgb(52, 50, 58)）：
 * 回傳其明度（0 至 1，三通道平均）與不透明度；無法解析時兩者皆 0。
 */
export function tintOf(colour: string): { light: number; solid: number } {
  const parts = /^rgba?\(([^)]*)\)$/.exec(colour.trim())?.[1].split(/[\s,/]+/).map(Number)
  if (!parts || parts.length < 3 || parts.some((part) => Number.isNaN(part))) return { light: 0, solid: 0 }
  return { light: (parts[0] + parts[1] + parts[2]) / 3 / 255, solid: parts[3] ?? 1 }
}

/** 邊緣光最多把背後畫面放大到的倍率（超出自身的部分）。 */
const MAX_RIM_GAIN = 3

/**
 * 邊緣光／陰影在濾鏡中的實際數值：
 * 濾鏡作用於玻璃色澤之下的背後畫面，故須按色澤遮住的份額補償，
 * 只提亮背後畫面本身、保留其顏色。
 */
export function rimNumbers(gain: number, shade: number, tint: { light: number; solid: number }) {
  const through = Math.max(0.05, 1 - tint.solid)
  return { gain: Math.min(MAX_RIM_GAIN, gain / through), shade: Math.min(1, shade / through) }
}

/** 玻璃目前的在場程度（--lg-arrival）；未設定時視為完全在場。 */
function presenceOf(style: CSSStyleDeclaration): number {
  const value = parseFloat(style.getPropertyValue('--lg-arrival'))
  return Number.isFinite(value) ? clampUnit(value) : 1
}

/**
 * 玻璃如何適應背後明暗：--lg-adapt 為由最暗到最亮的 veil 濃度表，
 * --lg-adapt-white 決定 veil 是白（提亮）還是黑（壓暗）；不適應時 null。
 */
function adaptOf(style: CSSStyleDeclaration): { table: string; white: boolean } | null {
  const table = style.getPropertyValue('--lg-adapt').trim()
  if (!table || table === 'none') return null
  return { table, white: styledNumber(style, '--lg-adapt-white') > 0 }
}

/** 把背後畫面的亮度轉成不透明度（veil 濃度表的輸入）。 */
const LIGHTNESS_MATRIX = '0 0 0 0 0  0 0 0 0 0  0 0 0 0 0  0.2126 0.7152 0.0722 0 0'

/** 由位移圖藍通道取出邊緣光：白色，不透明度為藍通道高出中點的部分。 */
const LIGHT_MATRIX = '0 0 0 0 1  0 0 0 0 1  0 0 0 0 1  0 0 2 0 -1'

/** 由位移圖藍通道取出邊緣陰影：黑色，強度按 strength 縮放。 */
function shadeMatrix(strength: number): string {
  return `0 0 0 0 0  0 0 0 0 0  0 0 0 0 0  0 0 ${(-2 * strength).toFixed(3)} 0 ${strength.toFixed(3)}`
}

/** 按目前在場程度與透鏡回歸進度，重寫濾鏡各參數。 */
function drawGlass(state: GlassState): void {
  const share = state.presence * state.returnShare
  state.bendNode?.setAttribute('scale', (state.fullScale * share).toFixed(2))
  state.filter.querySelector('[result="lit"]')?.setAttribute('k1', (state.rim.gain * share).toFixed(3))
  state.filter
    .querySelector('[result="shade"]')
    ?.setAttribute('values', shadeMatrix(state.rim.shade * share))
  if (state.adaptTable) {
    const table = state.adaptTable.map((solid) => (solid * state.presence).toFixed(3)).join(' ')
    state.filter.querySelector('feFuncA')?.setAttribute('tableValues', table)
  }
  if (state.groupBox) syncGroupFilter(state, state.groupBox)
}

/**
 * 側邊欄濾鏡的轉場群組副本：畫面切換時群組以實際繪製尺寸呈現，
 * 故副本的每個量度都要乘上介面縮放，否則透鏡與邊緣光會錯位。
 */
function syncGroupFilter(state: GlassState, group: { width: number; height: number; zoom: number }): void {
  if (!svgHolder) return
  if (!groupFilter) {
    groupFilter = document.createElementNS(SVG_NS, 'filter') as SVGFilterElement
    groupFilter.setAttribute('id', 'lg-sidebar-group')
    svgHolder.appendChild(groupFilter)
  }
  const copy = groupFilter
  for (const name of ['x', 'y', 'filterUnits', 'primitiveUnits', 'color-interpolation-filters']) {
    copy.setAttribute(name, state.filter.getAttribute(name) ?? '')
  }
  copy.setAttribute('width', (group.width * group.zoom).toFixed(2))
  copy.setAttribute('height', (group.height * group.zoom).toFixed(2))
  copy.innerHTML = state.filter.innerHTML
  const scaleAttr = (element: Element, name: string) => {
    element.setAttribute(name, (Number(element.getAttribute(name)) * group.zoom).toFixed(2))
  }
  copy.querySelectorAll('feImage').forEach((piece) => {
    for (const name of ['x', 'y', 'width', 'height']) scaleAttr(piece, name)
  })
  copy.querySelectorAll('feDisplacementMap').forEach((bend) => scaleAttr(bend, 'scale'))
  const page = document.documentElement.style
  page.setProperty('--lg-sidebar-lens', 'url(#lg-sidebar-group)')
  page.setProperty('--lg-sidebar-zoom', String(group.zoom))
}

/** 依玻璃目前樣式（邊緣光、陰影、色澤、適應表、在場程度）刷新濾鏡。 */
function relight(element: HTMLElement, state: GlassState): void {
  const style = getComputedStyle(element)
  state.rim = rimNumbers(
    styledNumber(style, '--lg-rim-gain'),
    styledNumber(style, '--lg-rim-shade'),
    tintOf(style.getPropertyValue('--glass')),
  )
  const adapt = adaptOf(style)
  state.adaptTable = adapt ? adapt.table.split(/\s+/).map(Number) : null
  if (adapt) {
    const colour = adapt.white ? '1' : '0'
    state.filter
      .querySelectorAll('feFuncR, feFuncG, feFuncB')
      .forEach((each) => each.setAttribute('intercept', colour))
  }
  state.presence = presenceOf(style)
  drawGlass(state)
}

/**
 * 在場程度變化期間逐幀跟隨（進場、元件自行關閉或隱藏時），
 * 直到動畫結束且數值穩定一小段時間為止。
 */
function followPresence(element: HTMLElement): void {
  const state = glassStates.get(element)
  if (!state || state.followFrame) return
  let settledFrames = 0
  const step = () => {
    state.followFrame = 0
    if (!element.isConnected || glassStates.get(element) !== state) return
    const present = presenceOf(getComputedStyle(element))
    if (present !== state.presence) {
      state.presence = present
      drawGlass(state)
      settledFrames = 0
    } else {
      settledFrames++
    }
    const moving = element.getAnimations().some((each) => each.playState === 'running')
    if (moving || settledFrames < 12) state.followFrame = requestAnimationFrame(step)
  }
  step()
}

// ---------------------------------------------------------------------------
// 尺寸量測、透鏡建立與回收
// ---------------------------------------------------------------------------

/** 透鏡進場所需時間，以及尺寸須穩定多久才重建透鏡（毫秒）。 */
const ARRIVAL_MS = 420
const SETTLED_MS = 140

function cornerRadius(element: HTMLElement, width: number, height: number): number {
  const value = getComputedStyle(element).borderTopLeftRadius
  const px = value.endsWith('%') ? (parseFloat(value) / 100) * Math.min(width, height) : parseFloat(value)
  return Math.min(Number.isFinite(px) ? px : 0, width / 2, height / 2)
}

function prefersReducedMotion(): boolean {
  return window.matchMedia('(prefers-reduced-motion: reduce)').matches
}

interface GlassSize {
  box: { width: number; height: number }
  width: number
  height: number
  radius: number
  large: boolean
  shaded: boolean
  adapted: boolean
  detail: number
  out: number
  zoom: number
  key: string
}

/**
 * 玻璃透鏡應以何尺寸建立及其識別鍵：
 * 以版面尺寸為準（backdrop filter 的座標空間就是元素的版面像素，
 * 與繪製縮放無關）；右側被裁切顯示時（--lg-cut）透鏡按可見形狀。
 */
function measureGlass(element: HTMLElement): GlassSize | null {
  const boxWidth = element.offsetWidth
  const height = element.offsetHeight
  if (boxWidth < 2 || height < 2) return null
  const cut = Math.max(0, parseFloat(element.style.getPropertyValue('--lg-cut')) || 0)
  const width = Math.max(2, Math.round(boxWidth - cut))
  const radius = cornerRadius(element, width, height)
  const large = Math.min(width, height) >= LARGE_MIN
  const style = getComputedStyle(element)
  const shaded = styledNumber(style, '--lg-rim-shade') > 0
  const adapted = adaptOf(style) !== null
  const zoom = (element as HTMLElement & { currentCSSZoom?: number }).currentCSSZoom || 1
  const detail = Math.min(2, Math.max(1, zoom))
  const out = element.classList.contains('lg-system') ? OUT : 0
  const marks = `${shaded ? 's' : ''}${adapted ? 'a' : ''}o${out}`
  const key = `${width}x${height}r${radius.toFixed(1)}${marks}@${detail.toFixed(2)}`
  return { box: { width: boxWidth, height }, width, height, radius, large, shaded, adapted, detail, out, zoom, key }
}

/** 尺寸變更後透鏡被撤下，待重建完成時在 ms 內逐漸回來。 */
function bringLensBack(state: GlassState, ms: number): void {
  cancelAnimationFrame(state.returnFrame)
  if (prefersReducedMotion() || ms <= 0) {
    state.returnShare = 1
    drawGlass(state)
    return
  }
  const began = performance.now()
  const step = (now: number) => {
    const share = clampUnit((now - began) / ms)
    state.returnShare = 1 - (1 - share) ** 3
    drawGlass(state)
    if (share < 1) state.returnFrame = requestAnimationFrame(step)
  }
  step(began)
}

/**
 * 濾鏡內部結構：先（視需要）適應層 veil，再位移彎曲，
 * 然後邊緣光與背後畫面相乘，最後（視需要）疊上邊緣陰影。
 * veil 與陰影只落在已有畫面之處（atop），背後無畫面時不留痕跡。
 */
function filterMarkup(size: GlassSize, tiles: Tile[]): string {
  const channels = ['R', 'G', 'B']
    .map((channel) => `<feFunc${channel} type="linear" slope="0" intercept="0" />`)
    .join('')
  const adaptPart = size.adapted
    ? `<feColorMatrix in="SourceGraphic" type="matrix" values="${LIGHTNESS_MATRIX}" result="veil" />` +
      `<feComponentTransfer in="veil" result="veiled">${channels}` +
      `<feFuncA type="table" tableValues="0 0" /></feComponentTransfer>` +
      `<feComposite in="veiled" in2="SourceGraphic" operator="atop" result="behind" />`
    : ''
  const mapPart =
    `<feFlood flood-color="rgb(128 128 128)" result="flat" />` +
    tiles
      .map(
        (tile, i) =>
          `<feImage href="${tile.href}" x="${tile.x}" y="${tile.y}" width="${tile.width}" ` +
          `height="${tile.height}" preserveAspectRatio="none" result="piece${i}" />`,
      )
      .join('') +
    `<feMerge result="map"><feMergeNode in="flat" />` +
    tiles.map((_, i) => `<feMergeNode in="piece${i}" />`).join('') +
    `</feMerge>`
  const bendPart =
    `<feDisplacementMap in="${size.adapted ? 'behind' : 'SourceGraphic'}" in2="map" ` +
    `scale="0" xChannelSelector="R" yChannelSelector="G" result="bent" />` +
    `<feColorMatrix in="map" type="matrix" values="${LIGHT_MATRIX}" result="light" />` +
    `<feComposite in="bent" in2="light" operator="arithmetic" k1="0" k2="1" k3="0" k4="0" result="lit" />`
  const shadePart = size.shaded
    ? `<feColorMatrix in="map" type="matrix" values="${shadeMatrix(0)}" result="shade" />` +
      `<feComposite in="shade" in2="lit" operator="atop" />`
    : ''
  return adaptPart + mapPart + bendPart + shadePart
}

function freshState(): GlassState {
  return {
    filterId: `lg-${++filterCounter}`,
    sizeKey: '',
    filter: document.createElementNS(SVG_NS, 'filter') as SVGFilterElement,
    bendNode: null,
    fullScale: 0,
    returnFrame: 0,
    settleTimer: 0,
    rim: { gain: 0, shade: 0 },
    adaptTable: null,
    presence: 1,
    followFrame: 0,
    returnShare: 1,
    groupBox: null,
  }
}

/** 建立（或按新尺寸／圓角重建）一塊玻璃的透鏡。 */
function shapeGlass(element: HTMLElement): void {
  const size = measureGlass(element)
  if (!size) return
  element.classList.toggle('lg-large', size.large)
  const existing = glassStates.get(element)
  if (existing?.sizeKey === size.key) {
    relight(element, existing)
    // 尺寸變動期間透鏡曾被撤下，回到原尺寸時重新掛上並逐漸回來。
    if (!element.style.getPropertyValue('--lg-lens')) {
      element.style.setProperty('--lg-lens', `url(#${existing.filterId})`)
      bringLensBack(existing, ARRIVAL_MS / 2)
    }
    return
  }
  const { tiles, scale } = lensMap(size.width, size.height, size.radius, size.shaded, size.detail, size.out)
  const state = existing ?? freshState()
  cancelAnimationFrame(state.returnFrame)
  state.sizeKey = size.key
  state.fullScale = scale
  state.groupBox = element.classList.contains('sidebar') ? { ...size.box, zoom: size.zoom } : null
  const { filter } = state
  filter.setAttribute('id', state.filterId)
  filter.setAttribute('x', '0')
  filter.setAttribute('y', '0')
  filter.setAttribute('width', String(size.box.width))
  filter.setAttribute('height', String(size.box.height))
  filter.setAttribute('filterUnits', 'userSpaceOnUse')
  filter.setAttribute('primitiveUnits', 'userSpaceOnUse')
  filter.setAttribute('color-interpolation-filters', 'sRGB')
  filter.innerHTML = filterMarkup(size, tiles)
  state.bendNode = filter.querySelector('feDisplacementMap')
  if (!existing) svgHolder?.appendChild(filter)
  glassStates.set(element, state)
  relight(element, state)
  element.style.setProperty('--lg-lens', `url(#${state.filterId})`)
  if (existing) bringLensBack(state, ARRIVAL_MS / 2)
}

/**
 * 玻璃尺寸或狀態變化時的處理：
 * 尺寸未變只刷新光效並跟隨在場程度；尺寸變了先撤下透鏡，
 * 待穩定後才重建（模糊效果期間保留）。
 */
function glassResized(element: HTMLElement): void {
  if (element.classList.contains('no-lens')) return
  const state = glassStates.get(element)
  if (!state) {
    shapeGlass(element)
    return
  }
  const size = measureGlass(element)
  if (!size) return
  if (size.key === state.sizeKey) {
    relight(element, state)
    followPresence(element)
    return
  }
  element.classList.toggle('lg-large', size.large)
  element.style.removeProperty('--lg-lens')
  window.clearTimeout(state.settleTimer)
  state.settleTimer = window.setTimeout(() => {
    if (element.isConnected) shapeGlass(element)
  }, SETTLED_MS)
}

/** 玻璃離開畫面時回收其濾鏡與所有計時／影格。 */
function forgetGlass(element: HTMLElement): void {
  const state = glassStates.get(element)
  if (!state) return
  cancelAnimationFrame(state.returnFrame)
  cancelAnimationFrame(state.followFrame)
  window.clearTimeout(state.settleTimer)
  state.filter.remove()
  glassStates.delete(element)
}

/** 新到場的玻璃逐漸成形：在場程度由 0 走到 1，疊加於元素自身的進場方式。 */
function materialise(element: HTMLElement): void {
  if (prefersReducedMotion() || typeof element.animate !== 'function') return
  element.animate([{ '--lg-arrival': 0 } as Keyframe, { '--lg-arrival': 1 } as Keyframe], {
    duration: ARRIVAL_MS,
    easing: 'cubic-bezier(0.22, 1, 0.36, 1)',
  })
}

/** 按下玻璃控件時，由按壓位置亮起（lg-lit），放開後熄滅。 */
function onPress(event: PointerEvent): void {
  const target = event.target instanceof Element ? event.target : null
  const glass = target?.closest<HTMLElement>('.glass')
  if (!glass || !target?.closest('button, [role="button"], a, input')) return
  const box = glass.getBoundingClientRect()
  glass.style.setProperty('--lg-x', `${((event.clientX - box.left) / Math.max(1, box.width)) * 100}%`)
  glass.style.setProperty('--lg-y', `${((event.clientY - box.top) / Math.max(1, box.height)) * 100}%`)
  glass.classList.add('lg-lit')
  const release = () => {
    glass.classList.remove('lg-lit')
    window.removeEventListener('pointerup', release, true)
    window.removeEventListener('pointercancel', release, true)
  }
  window.addEventListener('pointerup', release, true)
  window.addEventListener('pointercancel', release, true)
}

/**
 * 監看頁面中的玻璃元素：到場時建立透鏡（後到者逐漸成形），
 * 尺寸變動時撤下並於穩定後重建，離場時回收；同時處理按壓亮起。
 * 回傳停止監看的函數。
 */
export function startLiquidGlass(root: HTMLElement = document.body): () => void {
  svgHolder = document.createElementNS(SVG_NS, 'svg')
  svgHolder.setAttribute('aria-hidden', 'true')
  svgHolder.style.cssText = 'position:absolute;width:0;height:0;overflow:hidden;pointer-events:none'
  document.body.appendChild(svgHolder)
  const watched = new Set<HTMLElement>()
  const sizeObserver = new ResizeObserver((entries) => {
    for (const entry of entries) glassResized(entry.target as HTMLElement)
  })
  let started = false
  const take = (element: HTMLElement) => {
    if (watched.has(element)) return
    watched.add(element)
    // 覆蓋在頁面看不見的畫面（主機繪製的影片）之上時無可折射，只保留霜面。
    if (!element.classList.contains('no-lens')) {
      shapeGlass(element)
      sizeObserver.observe(element)
    }
    if (started) materialise(element)
    followPresence(element)
  }
  const drop = (element: HTMLElement) => {
    if (!watched.delete(element)) return
    sizeObserver.unobserve(element)
    element.style.removeProperty('--lg-lens')
    forgetGlass(element)
  }
  const scan = (node: Node) => {
    if (!(node instanceof HTMLElement)) return
    if (node.classList.contains('glass')) take(node)
    node.querySelectorAll<HTMLElement>('.glass').forEach(take)
  }
  const unscan = (node: Node) => {
    if (!(node instanceof HTMLElement)) return
    if (watched.has(node)) drop(node)
    node.querySelectorAll<HTMLElement>('.glass').forEach(drop)
  }
  scan(root)
  started = true
  const classChanges = new MutationObserver((records) => {
    for (const record of records) {
      if (record.type === 'attributes') {
        const element = record.target as HTMLElement
        // 外殼外觀改變時全部玻璃重新受光；個別玻璃的裁切／光效改變時跟隨其狀態。
        if (element.classList.contains('shell')) watched.forEach(glassResized)
        else if (!element.classList.contains('glass')) drop(element)
        else if (watched.has(element)) glassResized(element)
        else take(element)
        continue
      }
      record.removedNodes.forEach(unscan)
      record.addedNodes.forEach(scan)
    }
  })
  classChanges.observe(root, { childList: true, subtree: true, attributes: true, attributeFilter: ['class'] })
  // 玻璃自身或其容器的轉場／動畫開始時，跟隨其在場程度。
  const onMoving = (event: Event) => {
    if (!(event.target instanceof HTMLElement)) return
    if (watched.has(event.target)) followPresence(event.target)
    else if ((event as TransitionEvent).propertyName === '--lg-arrival') {
      event.target.querySelectorAll<HTMLElement>('.glass').forEach(followPresence)
    }
  }
  document.addEventListener('transitionrun', onMoving, true)
  document.addEventListener('animationstart', onMoving, true)
  window.addEventListener('pointerdown', onPress, true)
  return () => {
    classChanges.disconnect()
    sizeObserver.disconnect()
    document.removeEventListener('transitionrun', onMoving, true)
    document.removeEventListener('animationstart', onMoving, true)
    window.removeEventListener('pointerdown', onPress, true)
    watched.forEach(drop)
    svgHolder?.remove()
    svgHolder = null
    groupFilter = null
  }
}
