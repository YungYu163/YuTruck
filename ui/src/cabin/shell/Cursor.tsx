import { useEffect, useRef, useState } from 'react'
import { postToHost } from '../../shared/host'
import { useLive } from '../state/store'
import { lightUnder } from './cursorLight'

/** 滑鼠不移動、不點擊、不捲動時，游標停留多久才消失（毫秒）。 */
const IDLE_MS = 5000
/**
 * 游標查看其下方內容的頻率（毫秒）：移動時至多這麼密，靜止時則按此間隔查看
 * （頁面可以在它下方移動）。
 */
const LOOK_MOVING = 80
const LOOK_STILL = 250

interface PointerPoint {
  x: number
  y: number
  pressed: boolean
}

type PointRef = { current: { x: number; y: number } | null }

/**
 * 把游標下方是否淺色告知主機（由主機繪製游標時）：狀態改變時告知，主機開始
 * 繪製時亦再告知一次。
 */
function useReportLightToHost(byHost: boolean, light: boolean) {
  useEffect(() => {
    if (byHost) postToHost({ type: 'cursorLight', light })
  }, [byHost, light])
}

/**
 * 移動時與靜止時查看游標下方是甚麼：連續兩次查看結論一致，才真正改變淺色狀態，
 * 避免在邊界上閃爍。
 */
function useWatchLightUnder(where: PointRef, setLight: (light: boolean) => void) {
  useEffect(() => {
    let showing = false
    let pending = 0
    let lookedAt = 0
    const look = () => {
      const at = where.current
      if (!at) return
      lookedAt = performance.now()
      const wanted = lightUnder(at.x, at.y, showing)
      if (wanted === null) return
      pending = wanted === showing ? 0 : pending + 1
      if (pending >= 2) {
        showing = wanted
        pending = 0
        setLight(wanted)
      }
    }
    const moved = () => {
      if (performance.now() - lookedAt >= LOOK_MOVING) look()
    }
    window.addEventListener('pointermove', moved)
    const timer = setInterval(look, LOOK_STILL)
    return () => {
      window.removeEventListener('pointermove', moved)
      clearInterval(timer)
    }
  }, [])
}

/** 跟隨滑鼠位置與按下狀態；閒置逾時淡出，滑鼠離開頁面即消失。 */
function useTrackPointer(
  where: PointRef,
  setCursor: (cursor: PointerPoint | null) => void,
  setIdle: (idle: boolean) => void,
) {
  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined
    // 任何滑鼠操作都顯示游標並重新計時（按住按鈕時不計時：拖曳可以中途停頓，
    // 游標不應因此離開）。
    const awake = (pressed: boolean) => {
      setIdle(false)
      clearTimeout(timer)
      if (!pressed) timer = setTimeout(() => setIdle(true), IDLE_MS)
    }
    const move = (event: PointerEvent) => {
      const pressed = (event.buttons & 1) !== 0
      setCursor({ x: event.clientX, y: event.clientY, pressed })
      where.current = { x: event.clientX, y: event.clientY }
      awake(pressed)
    }
    const wheel = (event: WheelEvent) => awake((event.buttons & 1) !== 0)
    const leave = () => {
      clearTimeout(timer)
      setCursor(null)
      where.current = null
    }
    window.addEventListener('pointermove', move)
    window.addEventListener('pointerdown', move)
    window.addEventListener('pointerup', move)
    window.addEventListener('wheel', wheel, { passive: true })
    document.documentElement.addEventListener('pointerleave', leave)
    return () => {
      clearTimeout(timer)
      window.removeEventListener('pointermove', move)
      window.removeEventListener('pointerdown', move)
      window.removeEventListener('pointerup', move)
      window.removeEventListener('wheel', wheel)
      document.documentElement.removeEventListener('pointerleave', leave)
    }
  }, [])
}

/**
 * 玩家按住互動鍵時在畫面上指向的位置（主機把滑鼠以普通滑鼠事件送入，
 * crates/host/src/pointer.rs）。WebView2 在離屏時不繪製系統游標，故由頁面自行
 * 繪製：一個柔和的觸點跟隨滑鼠，按下時縮小，玩家放開互動鍵即消失（主機隨後把
 * 滑鼠移出頁面）。靜止達 `IDLE_MS`（未按下）便淡出，不遮擋地圖與圖像，直至滑鼠
 * 再次移動。位於淺色內容（淺色頁面、淺色封面）之上時轉為深色並漸變過渡
 * （cursorLight.ts），如 Apple Music 迷你播放器的做法。
 *
 * 若改由主機繪製（crates/host cursor.rs：滑鼠一移動便繪入遊戲擷取的畫面，頁面
 * 繪製的則遲三四幀），頁面便不繪製，只告知主機游標下方是否淺色。
 */
export function Cursor() {
  const [cursor, setCursor] = useState<PointerPoint | null>(null)
  const [idle, setIdle] = useState(false)
  const [light, setLight] = useState(false)
  const where = useRef<{ x: number; y: number } | null>(null)
  const byHost = useLive((state) => state.cursorByHost)

  useReportLightToHost(byHost, light)
  useWatchLightUnder(where, setLight)
  useTrackPointer(where, setCursor, setIdle)

  if (!cursor || byHost) return null
  return (
    // 外層元素只負責定位；內裏的圓點在按下時縮小。（若縮放定位元素本身，連其
    // 位置也會一併縮放，把圓點拉向左上角。）它有自己的轉場名稱，令畫面動畫
    // 期間仍保持即時並置於最上層（shell/transitions.css）。
    <div
      className={`cursor${idle ? ' idle' : ''}${light ? ' on-light' : ''}`}
      style={{ transform: `translate(${cursor.x}px, ${cursor.y}px)`, viewTransitionName: 'cursor' }}
      aria-hidden
    >
      <div className={cursor.pressed ? 'cursor-dot pressed' : 'cursor-dot'} />
    </div>
  )
}
