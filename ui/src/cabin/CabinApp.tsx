import { useEffect, useState } from 'react'
import { isInHost, postToHost } from '../shared/host'
import { appleMusicPlayer, pauseAppleMusicWithGame } from './apps/music/pauseWithGame'
import { BRIGHTNESS_STEP, keybinds, stepped } from './apps/keybinds'
import { oneAtATime } from './apps/oneAtATime'
import { pauseSpotifyWithGame, spotifyPlayer } from './apps/spotify/pauseWithGame'
import { pauseYouTubeWithGame, youtubePlayer } from './apps/youtube/pauseWithGame'
import { pauseYouTubeMusicWithGame, youtubeMusicPlayer } from './apps/youtubeMusic/pauseWithGame'
import { AppScreen } from './apps/AppScreen'
import { BootScreen } from './boot/BootScreen'
import { Dashboard } from './dashboard/Dashboard'
import { Home } from './home/Home'
import { followTruckersMp } from './maps/truckersmp'
import { logGuidance } from './maps/guidanceLog'
import { routeClicksDuringTransitions } from './shell/clickThrough'
import { installDragScroll } from './shell/dragScroll'
import { Cursor } from './shell/Cursor'
import { Shell } from './shell/Shell'
import { showBrightness, showVolume } from './shell/volumeShown'
import { type Route, routeKey } from './state/navigation'
import { nextPhaseAt, type PowerPhase } from './state/power'
import { meterFrames } from './state/frameMeter'
import { connectHost, useCabin, useLive } from './state/store'
import { useText } from './state/text'
import { followTimeZone } from './state/timeZone'

/**
 * 純瀏覽器預覽沒有貨車為螢幕供電，畫面如電器已開啟般顯示；`?power` 則在預覽中
 * 亦模擬真實電源程序（以 `useCabin.getState().powerEvent` 驅動）。
 */
const FOLLOW_POWER = isInHost() || new URLSearchParams(location.search).has('power')

/** 駕駛室的音樂播放器。 */
const PLAYERS = [youtubePlayer, spotifyPlayer, appleMusicPlayer, youtubeMusicPlayer]

/**
 * 駕駛室的背景服務，依開啟鏈的次序逐一啟動：先連接主機，再各播放器隨遊戲暫停、
 * 同一時間只播一個、遊戲內按鍵、貨車所在時區、TruckersMP、幀率量度、導航記錄、
 * 轉場點擊與拖曳捲動。每項各自一個 effect，卸載時各自清理。
 */
function useCabinServices() {
  useEffect(() => connectHost(), [])
  // YouTube、Spotify、Apple Music 與 YouTube Music 隨遊戲暫停（遊戲選單、切出
  // 視窗），之後繼續播放。
  useEffect(() => pauseYouTubeWithGame(), [])
  useEffect(() => pauseSpotifyWithGame(), [])
  useEffect(() => pauseAppleMusicWithGame(), [])
  useEffect(() => pauseYouTubeMusicWithGame(), [])
  // 同一時間只播一個：最新開始播放的繼續，其餘暫停（apps/oneAtATime.ts）。
  useEffect(() => oneAtATime(PLAYERS), [])
  // 玩家在遊戲中按下的自訂按鍵：音樂音量，或播放／暫停（apps/keybinds.ts）。
  useEffect(() => followKeybinds(), [])
  // 貨車所在地的時鐘：其國家時區，與遊戲自身時鐘一致（state/timeZone.ts）。
  useEffect(() => followTimeZone(), [])
  // TruckersMP：遊戲在其下運行時讀取其他玩家（地圖上的點、路線的交通）。
  useEffect(() => followTruckersMp(), [])
  // 遊戲運行期間頁面自身的幀率，供主機效能記錄（state/frameMeter.ts）。
  useEffect(() => meterFrames(), [])
  // 有路線時每 30 秒把顯示中的導航指示記入主機記錄（maps/guidanceLog.ts）。
  useEffect(() => logGuidance(), [])
  useEffect(() => routeClicksDuringTransitions(), [])
  // 清單可拖曳捲動，如觸控螢幕（駕駛室用的是滑鼠）。
  useEffect(() => installDragScroll(), [])
}

/** 頁面語言，令全大寫文字跟隨其規則（土耳其語：i 變 İ 而非 I）。 */
function useDocumentLanguage() {
  const { locale } = useText()
  useEffect(() => {
    document.documentElement.lang = locale
  }, [locale])
}

/** 駕駛室畫面：開機程序之後，目前路線的畫面置於外殼之內。 */
export function CabinApp() {
  const route = useCabin((state) => state.navigation.route)
  const phase = useCabin((state) => state.power.phase)
  useCabinServices()
  useDocumentLanguage()
  usePowerClock()
  const entering = usePowerOnEntry(phase)
  // 供主機啟動記錄：每個開機畫面出現的時刻。
  useEffect(() => postToHost({ type: 'startup', stage: `power ${phase}` }), [phase])

  const powered = !FOLLOW_POWER || phase === 'on'

  return (
    <Shell
      entering={entering}
      overlay={
        <>
          {FOLLOW_POWER && phase !== 'on' && <BootScreen phase={phase} />}
          {/* 純瀏覽器中本來已有系統游標。 */}
          {isInHost() && <Cursor />}
        </>
      }
    >
      {/* 畫面在電源開啟時掛載，並在開機後淡入。 */}
      {powered && <Screens route={route} />}
    </Shell>
  )
}

/**
 * 處理玩家在遊戲中按下的每個自訂按鍵，作用於駕駛室播放器，並顯示它所設的音量；
 * 亮度按鍵則逐格調整螢幕亮度（與設定中的滑桿相同），以音量的方式顯示。回傳
 * 停止處理的函數。
 */
function followKeybinds(): () => void {
  const binds = keybinds(PLAYERS)
  const stop = useLive.subscribe((live, before) => {
    if (!live.keybind || live.keybind.count === before.keybind?.count) return
    const { action } = live.keybind
    if (action === 'brightnessDown' || action === 'brightnessUp') {
      const { brightness, setBrightness } = useCabin.getState()
      const level = stepped(brightness, action === 'brightnessUp' ? 1 : -1, BRIGHTNESS_STEP)
      setBrightness(level)
      showBrightness(level)
      return
    }
    const shown = binds.press(action)
    if (shown) showVolume(shown.volume)
  })
  return () => {
    stop()
    binds.stop()
  }
}

/** 須與 shell.css 的 --motion-duration 一致：首個畫面淡入所需時間。 */
const ENTRY_MS = 650

/** 電源程序結束後的最初時刻為真，期間首個畫面淡入。 */
function usePowerOnEntry(phase: PowerPhase): boolean {
  const [entering, setEntering] = useState(false)
  // 在渲染期間調整狀態：phase 是此狀態跟隨的 prop 類數值。
  const [lastPhase, setLastPhase] = useState(phase)
  if (phase !== lastPhase) {
    setLastPhase(phase)
    if (phase === 'on') setEntering(true)
  }
  useEffect(() => {
    if (!entering) return
    const timer = setTimeout(() => setEntering(false), ENTRY_MS)
    return () => clearTimeout(timer)
  }, [entering])
  return entering
}

/**
 * 有時限的電源階段（splash、connecting）到時推進。計時器可能稍早觸發（瀏覽器
 * 把延遲向下取整至整毫秒），故其 tick 標示它所定的時刻為最早：若 tick 未能
 * 推進階段，階段便會停在那裏，再沒有計時器重試。
 */
function usePowerClock() {
  const power = useCabin((state) => state.power)
  const powerEvent = useCabin((state) => state.powerEvent)
  useEffect(() => {
    const due = nextPhaseAt(power)
    if (due === null) return
    const wait = Math.ceil(Math.max(0, due - performance.now()))
    const timer = setTimeout(() => powerEvent({ type: 'tick', at: Math.max(performance.now(), due) }), wait)
    return () => clearTimeout(timer)
  }, [power, powerEvent])
}

/** 須與 shell/transitions.css 的 --switch-duration 一致。 */
const SWITCH_MS = 420

/** 正在離場的基礎畫面，及其去向。 */
type LeavingScreen = { route: Route; to: 'home' | 'dashboard' }

/**
 * 路線對應的畫面。Home 與 Dashboard 即時互換位置：舊畫面多留一刻，移動並淡出，
 * 新畫面同時進入（shell/transitions.css）。其他切換即時替換；應用開啟則由
 * View Transitions 動畫處理（state/launch.ts）。切換期間再按，由當下位置開始
 * 下一次切換。
 */
function Screens({ route }: { route: Route }) {
  const [shown, setShown] = useState(route)
  const [leaving, setLeaving] = useState<LeavingScreen | null>(null)

  // 在渲染期間調整狀態：顯示中的畫面跟隨路線。
  if (routeKey(route) !== routeKey(shown)) {
    const betweenBases = shown.kind !== 'app' && route.kind !== 'app'
    setLeaving(betweenBases ? { route: shown, to: route.kind as 'home' | 'dashboard' } : null)
    setShown(route)
  }

  // 切換在動畫結束時完結：動畫在切換後首幀才開始，忙碌的頁面遲繪該幀
  // （Dashboard 啟動其地圖），由切換時刻起計的計時器會在動畫結束前把它截斷。
  // 計時器只為動畫永不運行時而設。
  useEffect(() => {
    if (!leaving) return
    const timer = setTimeout(() => setLeaving(null), SWITCH_MS * 3)
    return () => clearTimeout(timer)
  }, [leaving])

  const switching = leaving ? ` to-${leaving.to}` : ''
  return (
    <>
      {leaving && (
        <div key={`out:${routeKey(leaving.route)}`} className={`screen-slot leaving${switching}`} aria-hidden>
          <RouteScreen route={leaving.route} />
        </div>
      )}
      <div
        key={routeKey(shown)}
        className={leaving ? `screen-slot entering${switching}` : 'screen-slot'}
        // 只認它自身的動畫，不是其圖標的（圖標的動畫亦會冒泡至此）。
        onAnimationEnd={(event) => {
          if (leaving && event.target === event.currentTarget) setLeaving(null)
        }}
      >
        <RouteScreen route={shown} />
      </div>
    </>
  )
}

/** 一條路線的畫面。 */
function RouteScreen({ route }: { route: Route }) {
  if (route.kind === 'home') return <Home />
  if (route.kind === 'dashboard') return <Dashboard />
  if (route.kind === 'app') return <AppScreen app={route.app} />
}
