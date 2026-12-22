import { routeKey } from './navigation'
import { useCabin, useLive } from './store'

// 駕駛室頁面自己的幀時鐘，供主機的效能行使用：數動畫幀、其中遲到的
// （頁面在等處理器或顯示卡）、以及每秒顯示的是哪個畫面；主機每寫一
// 行效能記錄就取走一次（`yestplayReport()`，取走後重新起數）。配合
// Windows 擷取到的幀，可以分清畫面慢是頁面本身慢、還是擷取慢，
// 以及是哪個畫面在慢。

/** 幀間隔達這麼多毫秒或以上，算遲到：頁面等過處理器或顯示卡。 */
const SLOW_MS = 50

/** 頁面隨主機每行效能記錄交出的數字（`yestplayReport()`）。 */
export interface FrameReport {
  /** 上一行以來的動畫幀數。 */
  frames: number
  /** 其中與上一幀相隔 `SLOW_MS` 或以上的。 */
  slow: number
  /** 每個畫面顯示了多少秒（`maps`、`home`、`dashboard`、`off`、`truck` 等）。 */
  screens: Record<string, number>
}

/** 駕駛室現在顯示的畫面名稱（應用用自己的 id，例如 `maps`）。 */
export function screenName(): string {
  const { power, truckScreen, navigation } = useCabin.getState()
  if (power.phase !== 'on') return 'off'
  if (truckScreen) return 'truck'
  return routeKey(navigation.route).replace(/^app:/, '')
}

export function meterFrames(): () => void {
  let frames = 0
  let slow = 0
  let screens: Record<string, number> = {}
  // 現在數幀的那一圈（每次啟動是新的一圈；舊圈在下一幀自行停下）。
  let loop = 0
  let running = false
  let shownEach: ReturnType<typeof setInterval> | undefined

  const follow = (on: boolean) => {
    if (on === running) return
    running = on
    const mine = ++loop
    clearInterval(shownEach)
    if (!on) return
    let last: number | null = null
    const tick = (now: number) => {
      if (mine !== loop) return
      frames++
      if (last !== null && now - last >= SLOW_MS) slow++
      last = now
      requestAnimationFrame(tick)
    }
    requestAnimationFrame(tick)
    shownEach = setInterval(() => {
      const name = screenName()
      screens[name] = (screens[name] ?? 0) + 1
    }, 1000)
  }

  const taker = window as { yestplayReport?: () => FrameReport }
  taker.yestplayReport = () => {
    const report = { frames, slow, screens }
    frames = 0
    slow = 0
    screens = {}
    return report
  }

  // 只在遊戲運行（有遙測）時數幀。
  follow(useLive.getState().telemetry !== null)
  const stop = useLive.subscribe((live) => follow(live.telemetry !== null))
  return () => {
    stop()
    follow(false)
    clearInterval(shownEach)
    delete taker.yestplayReport
  }
}
