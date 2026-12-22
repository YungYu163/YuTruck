// 拖曳捲動：駕駛室用的是滑鼠而非手指，列表在按住拖曳時跟隨游標，
// 放開後依速度滑行一段，或停靠到最近的吸附點。
// 全頁共用一個處理器：哪個列表可捲，就以這種方式捲。
//
// 拖曳方向決定要找哪個可捲容器（橫向拖曳捲橫向列表，縱向則捲外層）；
// 放開位置不應再觸發點擊。自帶拖曳行為的控件（滑桿、播放進度條、
// 鍵盤、地圖等）不介入，交回它們自行處理。

/** 按住後移動超過此距離（頁面像素）才算拖曳，否則仍是點擊。 */
export const DRAG_FROM = 8

/** 滑行衰減：速度（像素／毫秒）每毫秒按此比例減少。 */
export const GLIDE_FALL = 0.004
/** 速度低於此值（像素／毫秒）時滑行停止。 */
export const GLIDE_STOP = 0.02
/** 放開速度的取樣窗：以最後這段時間（毫秒）的移動計算。 */
export const SPEED_WINDOW = 80

/** 不作拖曳捲動的元素：本身已有拖曳行為的控件。 */
const OWN_DRAG_SELECTOR =
  '[role="slider"], input, textarea, select, .yt-bar, .keyboard, .maplibregl-canvas, [data-own-drag]'

export type Axis = 'x' | 'y'

/** 拖曳方向；仍在起始點 `DRAG_FROM` 範圍內時回傳 null。 */
export function dragAxis(dx: number, dy: number): Axis | null {
  if (Math.hypot(dx, dy) < DRAG_FROM) return null
  return Math.abs(dx) > Math.abs(dy) ? 'x' : 'y'
}

/** 最後 `SPEED_WINDOW` 毫秒內的移動速度（像素／毫秒）；樣本為（時間，位置）。 */
export function releaseSpeed(samples: readonly [number, number][]): number {
  if (samples.length < 2) return 0
  const [lastTime, lastAt] = samples[samples.length - 1]
  const first = samples.find(([time]) => lastTime - time <= SPEED_WINDOW) ?? samples[0]
  const elapsed = lastTime - first[0]
  return elapsed > 0 ? (lastAt - first[1]) / elapsed : 0
}

/** 以 `speed`（像素／毫秒）滑行時，衰減過程中走過的總距離。 */
export function glideDistance(speed: number): number {
  return Math.abs(speed) < GLIDE_STOP ? 0 : speed / GLIDE_FALL
}

/** 元素沿指定軸是否真的可捲（溢出設定允許且內容超出可視範圍）。 */
function scrollsAlong(element: Element, axis: Axis): boolean {
  const style = getComputedStyle(element)
  const overflow = axis === 'x' ? style.overflowX : style.overflowY
  if (overflow !== 'auto' && overflow !== 'scroll') return false
  return axis === 'x'
    ? element.scrollWidth > element.clientWidth + 1
    : element.scrollHeight > element.clientHeight + 1
}

/** 由起始元素向上找最近一個沿該軸可捲的容器。 */
function scrollerFor(start: Element, axis: Axis): HTMLElement | null {
  for (let node: Element | null = start; node; node = node.parentElement) {
    if (node instanceof HTMLElement && scrollsAlong(node, axis)) return node
  }
  return null
}

function scrollOffset(element: HTMLElement, axis: Axis): number {
  return axis === 'x' ? element.scrollLeft : element.scrollTop
}

function applyScroll(element: HTMLElement, axis: Axis, value: number): void {
  if (axis === 'x') element.scrollLeft = value
  else element.scrollTop = value
}

interface PressState {
  target: Element
  x: number
  y: number
  pointer: number
}

interface DragState {
  scroller: HTMLElement
  axis: Axis
  from: number
  start: number
  samples: [number, number][]
  snap: string
}

/** 吞掉拖曳放開後緊隨而來的一次點擊，避免誤觸放開位置的控件。 */
function swallowNextClick(): void {
  const swallow = (click: Event) => {
    click.stopPropagation()
    click.preventDefault()
  }
  window.addEventListener('click', swallow, { capture: true, once: true })
  setTimeout(() => window.removeEventListener('click', swallow, { capture: true }), 0)
}

/** 吸附型列表放開後的停靠：沿拋出方向平滑捲一段，再由吸附點接手。 */
function settleOnSnap(scroller: HTMLElement, axis: Axis, speed: number): void {
  const by = glideDistance(speed) * 0.35
  scroller.scrollBy(axis === 'x' ? { left: by, behavior: 'smooth' } : { top: by, behavior: 'smooth' })
}

/**
 * 啟用全頁拖曳捲動，回傳停用函數。
 * 按壓、拖曳與滑行動畫的狀態都收在閉包內，停用時一併取消滑行。
 */
export function installDragScroll(): () => void {
  let press: PressState | null = null
  let drag: DragState | null = null
  let glideFrame = 0

  const beginGlide = (scroller: HTMLElement, axis: Axis, speed: number) => {
    let velocity = speed
    let last = performance.now()
    const step = (now: number) => {
      const elapsed = Math.min(now - last, 50)
      last = now
      applyScroll(scroller, axis, scrollOffset(scroller, axis) + velocity * elapsed)
      velocity *= (1 - GLIDE_FALL) ** elapsed
      if (Math.abs(velocity) >= GLIDE_STOP) glideFrame = requestAnimationFrame(step)
    }
    if (Math.abs(velocity) >= GLIDE_STOP) glideFrame = requestAnimationFrame(step)
  }

  const onDown = (event: PointerEvent) => {
    cancelAnimationFrame(glideFrame)
    if (event.button !== 0 || !(event.target instanceof Element)) return
    if (event.target.closest(OWN_DRAG_SELECTOR)) return
    press = { target: event.target, x: event.clientX, y: event.clientY, pointer: event.pointerId }
  }

  const startDrag = (event: PointerEvent): boolean => {
    if (!press) return false
    const axis = dragAxis(event.clientX - press.x, event.clientY - press.y)
    if (!axis) return false
    const scroller = scrollerFor(press.target, axis)
    if (!scroller) {
      press = null
      return false
    }
    // 拖曳期間先關掉吸附，否則列表會在每次移動時被拉回吸附點。
    const snap = scroller.style.scrollSnapType
    scroller.style.scrollSnapType = 'none'
    const from = axis === 'x' ? press.x : press.y
    drag = { scroller, axis, from, start: scrollOffset(scroller, axis), samples: [], snap }
    return true
  }

  const onMove = (event: PointerEvent) => {
    if (!press || event.pointerId !== press.pointer) return
    if (!drag && !startDrag(event)) return
    if (!drag) return
    const at = drag.axis === 'x' ? event.clientX : event.clientY
    applyScroll(drag.scroller, drag.axis, drag.start - (at - drag.from))
    drag.samples.push([event.timeStamp, at])
    if (drag.samples.length > 32) drag.samples.shift()
  }

  const onUp = (event: PointerEvent) => {
    if (!press || event.pointerId !== press.pointer) return
    press = null
    if (!drag) return
    const { scroller, axis, samples, snap } = drag
    drag = null
    swallowNextClick()
    const speed = -releaseSpeed(samples)
    scroller.style.scrollSnapType = snap
    if (getComputedStyle(scroller).scrollSnapType !== 'none') {
      settleOnSnap(scroller, axis, speed)
      return
    }
    beginGlide(scroller, axis, speed)
  }

  const bindings = [
    ['pointerdown', onDown],
    ['pointermove', onMove],
    ['pointerup', onUp],
    ['pointercancel', onUp],
  ] as const
  for (const [type, handler] of bindings) window.addEventListener(type, handler, true)
  return () => {
    cancelAnimationFrame(glideFrame)
    for (const [type, handler] of bindings) window.removeEventListener(type, handler, true)
  }
}
