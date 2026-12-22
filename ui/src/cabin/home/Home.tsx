import { type PointerEvent as ReactPointerEvent, useLayoutEffect, useRef, useState } from 'react'
import { useAppIcon } from '../state/hooks'
import { type AppId, APPS, RELEASED_APP_IDS } from '../state/apps'
import { useLaunchStyle } from '../state/launch'
import { go, useCabin, useLive } from '../state/store'
import { useText } from '../state/text'
import { textScale } from '../state/textSize'
import { DRAG_FROM, releaseSpeed } from '../shell/dragScroll'
import { CELL, COMPACT_CELL, EDGE_GIVE, LABEL_LINES, pagesOf, pageSize, rowLayout, settlePage } from './pages'
import './home.css'

/** 一次按下：指標編號、起點、是否已成拖曳、移動取樣（時間, x），
 * 以及螢幕像素對頁面像素的比例（駕駛室按螢幕縮放繪製）。 */
interface Press {
  pointer: number
  x: number
  y: number
  dragging: boolean
  samples: [number, number][]
  ratio: number
}

interface HomeSize {
  columns: number
  rows: number
  compact: boolean
  height: number
}

/** 永遠顯示的應用（其餘按玩家在設定啟用的顯示，次序跟 RELEASED_APP_IDS）。 */
const ALWAYS_SHOWN: ReadonlySet<AppId> = new Set<AppId>(['maps', 'reefer', 'settings'])

/** 量度每個應用標籤實際佔的行數（長名稱佔兩行，行高按需要定）。 */
function measureLabelLines(element: HTMLElement): Partial<Record<AppId, number>> {
  const found: Partial<Record<AppId, number>> = {}
  for (const label of element.querySelectorAll<HTMLElement>('.app .label')) {
    const app = label.parentElement?.dataset.app as AppId | undefined
    if (!app) continue
    const style = getComputedStyle(label)
    const line = parseFloat(style.lineHeight)
    const text = label.clientHeight - parseFloat(style.paddingTop) - parseFloat(style.paddingBottom)
    found[app] = line > 0 ? Math.min(LABEL_LINES, Math.max(1, Math.round(text / line))) : 1
  }
  return found
}

/**
 * CarPlay 式主畫面：側欄旁的應用格，如 CarPlay 分頁——欄行數按螢幕
 * 放得下多少（pages.ts，一行四個），下一頁橫拖即達，下方每頁一圓點。
 * 各頁是一條以 transform 移動的軌道：跟隨拖曳，放手時永遠滑到停定的
 * 那一頁（settlePage），由放手位置出發（2026-11-11 定案：拖到六成
 * 放手，頁面「直接吸過去」；捲動吸附在拖曳結束重開時，會在平滑捲動
 * 開始前先跳到那一頁）。
 */
export function Home() {
  const pagesElement = useRef<HTMLDivElement>(null)
  const [size, setSize] = useState<HomeSize>({ columns: 4, rows: 2, compact: false, height: 0 })
  const [page, setPage] = useState(0)
  const track = useRef<HTMLDivElement>(null)
  const press = useRef<Press | null>(null)
  // 標籤隨玩家文字大小放大，格子跟著放大。
  const scale = textScale(useCabin((state) => state.textSize))
  const names = useText().apps
  const appsShown = useLive((state) => state.appsShown)
  const visibleApps = RELEASED_APP_IDS.filter(
    (app) => ALWAYS_SHOWN.has(app) || appsShown[app as keyof typeof appsShown],
  )
  const [lines, setLines] = useState<Partial<Record<AppId, number>>>({})

  // 量度可用範圍，定欄行數與是否 compact；範圍或文字大小變時重量。
  useLayoutEffect(() => {
    const element = pagesElement.current
    if (!element) return
    const measure = () => {
      const next = { ...pageSize(element.clientWidth, element.clientHeight, scale), height: element.clientHeight }
      setSize((current) =>
        current.columns === next.columns &&
        current.rows === next.rows &&
        current.compact === next.compact &&
        current.height === next.height
          ? current
          : next,
      )
    }
    measure()
    const resized = new ResizeObserver(measure)
    resized.observe(element)
    return () => resized.disconnect()
  }, [scale])

  // 標籤行數，按欄寬量：欄數、文字或其大小變時重量，網頁字體載入後
  // 再量一次（後備字體的換行位置不同）。
  useLayoutEffect(() => {
    const element = pagesElement.current
    if (!element) return
    const count = () => {
      const found = measureLabelLines(element)
      setLines((current) => (visibleApps.every((app) => current[app] === found[app]) ? current : found))
    }
    count()
    let active = true
    document.fonts.ready.then(() => active && count())
    return () => {
      active = false
    }
  }, [size.columns, size.compact, scale, names, visibleApps.length])

  const cell = size.compact ? COMPACT_CELL : CELL
  const rows = rowLayout(
    cell,
    scale,
    size.height,
    size.columns,
    size.rows,
    visibleApps.map((app) => lines[app] ?? 1),
  )
  const pages = pagesOf(visibleApps, size.columns * rows.rows)
  const last = pages.length - 1
  const shown = Math.min(page, last)

  /** 把軌道放到第 at 頁再偏移 offset（頁面像素）：animate 時滑過去，否則即時。 */
  const place = (at: number, offset: number, animate: boolean) => {
    const element = track.current
    if (!element) return
    element.classList.toggle('dragging', !animate)
    element.style.transform = `translateX(calc(${-at * 100}% + ${offset}px))`
  }
  // 顯示頁變時（按圓點、頁數減少）滑到該頁。
  useLayoutEffect(() => place(shown, 0, true), [shown])

  const turnTo = (index: number) => {
    setPage(index)
    place(index, 0, true)
  }

  const down = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return
    const element = event.currentTarget
    const ratio = element.clientWidth > 0 ? element.getBoundingClientRect().width / element.clientWidth : 1
    press.current = {
      pointer: event.pointerId,
      x: event.clientX,
      y: event.clientY,
      dragging: false,
      samples: [],
      ratio: ratio > 0 ? ratio : 1,
    }
  }

  const move = (event: ReactPointerEvent<HTMLDivElement>) => {
    const pressed = press.current
    if (!pressed || pressed.pointer !== event.pointerId) return
    // 按鈕其實已放開：放開事件從未到達（2026-11-13 駕駛室實況：拖到
    // 螢幕邊緣放手，頁面繼續跟著滑鼠）。在此放手。
    if ((event.buttons & 1) === 0) {
      up(event)
      return
    }
    const dx = (event.clientX - pressed.x) / pressed.ratio
    if (!pressed.dragging) {
      const dy = (event.clientY - pressed.y) / pressed.ratio
      if (Math.hypot(dx, dy) < DRAG_FROM) return
      if (Math.abs(dy) > Math.abs(dx)) {
        press.current = null
        return
      }
      pressed.dragging = true
      event.currentTarget.setPointerCapture(event.pointerId)
    }
    pressed.samples.push([event.timeStamp, event.clientX / pressed.ratio])
    if (pressed.samples.length > 32) pressed.samples.shift()
    // 拖過第一頁或最後一頁時有彈性。
    const beyond = (shown === 0 && dx > 0) || (shown === last && dx < 0)
    place(shown, beyond ? dx * EDGE_GIVE : dx, false)
  }

  const up = (event: ReactPointerEvent<HTMLDivElement>) => {
    const pressed = press.current
    if (!pressed || pressed.pointer !== event.pointerId) return
    press.current = null
    if (!pressed.dragging) return
    swallowNextClick()
    // 放手位置作準：放手前停住不動不算撥動（之前的移動雖快）。
    // 取消或失去捕捉不報位置：用最後移動到的位置。
    const here = event.type === 'pointerup' || event.type === 'pointermove'
    const x = here ? event.clientX / pressed.ratio : (pressed.samples.at(-1)?.[1] ?? pressed.x / pressed.ratio)
    if (here) pressed.samples.push([event.timeStamp, x])
    const width = pagesElement.current?.clientWidth ?? 1
    const offset = x - pressed.x / pressed.ratio
    const target = settlePage(shown, pages.length, offset, width, releaseSpeed(pressed.samples))
    setPage(target)
    place(target, 0, true)
  }

  return (
    <section className="screen home" aria-label="Home">
      <div
        ref={pagesElement}
        className={size.compact ? 'home-pages compact' : 'home-pages'}
        // 自行處理拖曳（頁面拖曳捲動避開它：shell/dragScroll.ts）。
        data-own-drag
        onPointerDown={down}
        onPointerMove={move}
        onPointerUp={up}
        onPointerCancel={up}
        // 指標被奪走而無放開（失去捕捉）：在最後位置放手。
        onLostPointerCapture={up}
      >
        <div ref={track} className="home-track">
          {pages.map((apps, index) => (
            <div
              key={index}
              className="home-grid"
              // 每頁都有整頁格線：應用較少的頁，位置與第一頁相同。
              // 行數以第一頁填滿的為準，不是放得下的全部：七個應用
              // 兩行置中，不貼三行之頂（2026-10-24：「圖標太近頂」）。
              style={{
                gridTemplateColumns: `repeat(${size.columns}, minmax(0, 1fr))`,
                gridTemplateRows: rows.heights.map((height) => `${height}px`).join(' '),
                rowGap: rows.gap,
              }}
            >
              {apps.map((id) => (
                <HomeApp key={id} app={id} />
              ))}
            </div>
          ))}
        </div>
      </div>
      {pages.length > 1 && <HomeDots count={pages.length} shown={shown} onTurn={turnTo} />}
    </section>
  )
}

/** 拖曳放手處下方的東西不算被按：拖曳本身就是手勢，吞掉隨後的 click。 */
function swallowNextClick() {
  const swallow = (click: Event) => {
    click.stopPropagation()
    click.preventDefault()
  }
  window.addEventListener('click', swallow, { capture: true, once: true })
  setTimeout(() => window.removeEventListener('click', swallow, { capture: true }), 0)
}

/** 頁面圓點：每頁一個，按下跳到該頁，顯示中的標示出來。 */
function HomeDots({ count, shown, onTurn }: { count: number; shown: number; onTurn(index: number): void }) {
  return (
    <div className="home-dots">
      {Array.from({ length: count }, (_, index) => (
        <button
          key={index}
          type="button"
          className={index === shown ? 'home-dot shown' : 'home-dot'}
          aria-label={`${index + 1} / ${count}`}
          aria-current={index === shown}
          onClick={() => onTurn(index)}
        />
      ))}
    </div>
  )
}

/** 主畫面上的一個應用。其圖標是應用開啟時放大出來、關閉時縮回去之處。 */
function HomeApp({ app }: { app: AppId }) {
  const launch = useLaunchStyle(app, { kind: 'icon', origin: 'home' })
  const text = useText()
  const icon = useAppIcon(APPS[app].icon)
  return (
    <button type="button" className="app" data-app={app} onClick={() => go({ type: 'openApp', app }, 'home')}>
      <img src={icon} alt="" style={launch} />
      <span className="label">{text.apps[app]}</span>
    </button>
  )
}
