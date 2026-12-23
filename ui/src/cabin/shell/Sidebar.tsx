import { formatGameTime } from '../../shared/format'
import { useAppIcon, useClockStyle, useScreenProfile } from '../state/hooks'
import { type AppId, APPS } from '../state/apps'
import { LAUNCH_STYLE, useCarriesLaunch } from '../state/launch'
import { homeButtonTarget, sidebarApps } from '../state/navigation'
import { go, useCabin, useLive } from '../state/store'
import { useText } from '../state/text'
import { cabClock } from '../../shared/host'
import { SearchGlyph } from '../keyboard/glyphs'
import { useMapSearchPanel } from '../maps/MapSearch'

/** 可由玩家選擇顯示與否的音樂類應用；關閉顯示的不佔側欄位置。 */
const TOGGLEABLE_MUSIC_APPS = ['music', 'spotify', 'youtube', 'youtubeMusic'] as const

/** 側欄頂部的狀態列：遊戲時鐘與訊號。 */
function StatusBlock({ timeLabel }: { timeLabel: string }) {
  return (
    <div className="status">
      <div className="time">{timeLabel}</div>
      {/* 電話遙控（規劃中）回報真實電話之前，先作佔位。 */}
      <div className="signal">
        <SignalBars /> 5G
      </div>
    </div>
  )
}

/** 側欄底部的按鈕：返回貨車畫面（平板版除外）與 Home／Dashboard 切換。 */
function SidebarActions({ tablet, homeTarget }: { tablet: boolean; homeTarget: 'home' | 'dashboard' }) {
  return (
    <div className="sidebar-actions">
      {/* YestPlay 平板版不顯示：它不是任何貨車的畫面，沒有可交還的對象。 */}
      {!tablet && (
        <button
          type="button"
          className="sidebar-button truck-button"
          aria-label="Truck screen"
          onClick={() => useCabin.getState().setTruckScreen(true)}
        >
          <TruckGlyph />
        </button>
      )}
      {/* 圖標即去向：應用格（Home）或 Dashboard。 */}
      <button
        type="button"
        className="sidebar-button home-button"
        aria-label={homeTarget === 'home' ? 'Home' : 'Dashboard'}
        onClick={() => go({ type: 'pressHome' })}
      >
        <GridGlyph shown={homeTarget === 'home'} />
        <DashboardGlyph shown={homeTarget === 'dashboard'} />
      </button>
    </div>
  )
}

/**
 * CarPlay 側欄：時鐘與訊號、每類應用各一個（最近使用的地圖應用、音樂應用等，見
 * `sidebarApps`），底部則是貨車按鈕（返回貨車自身畫面，如 CarPlay 的汽車按鈕）
 * 與 Home 按鈕。
 */
export function Sidebar() {
  const recents = useCabin((state) => state.navigation.recents)
  const route = useCabin((state) => state.navigation.route)
  const homeTarget = useCabin((state) => homeButtonTarget(state.navigation))
  const gameTime = useLive((state) => (state.telemetry ? cabClock(state.telemetry, state.clockShift) : null))
  const appsShown = useLive((state) => state.appsShown)
  const hidden = new Set<AppId>(TOGGLEABLE_MUSIC_APPS.filter((app) => !appsShown[app]))
  const profile = useScreenProfile()
  const apps = sidebarApps(recents, profile.recents ?? 3, hidden)
  const clock = useClockStyle(false)
  const tablet = useLive((state) => state.screenLayout === 'tablet')
  const text = useText()

  return (
    // 它有自己的轉場名稱：畫面切換時保持原位（shell/transitions.css）。
    <aside className="sidebar glass lg-system" style={{ viewTransitionName: 'sidebar' }}>
      <StatusBlock timeLabel={gameTime === null ? '--:--' : formatGameTime(gameTime, clock)} />
      <nav className="recent" aria-label="Apps">
        {/* 搜尋併入左欄（Yu 2026-12-23）：地圖上不再浮搜尋標，點此開地圖並開啟搜尋面板。 */}
        <button
          type="button"
          className="sidebar-search"
          aria-label={text.search}
          onClick={() => {
            useMapSearchPanel.getState().setOpen(true)
            if (!(route.kind === 'app' && route.app === 'maps')) go({ type: 'openApp', app: 'maps' }, 'sidebar')
          }}
        >
          <SearchGlyph />
        </button>
        {apps.map((app) => (
          <RecentApp key={app} app={app} current={route.kind === 'app' && route.app === app} />
        ))}
      </nav>
      <SidebarActions tablet={tablet} homeTarget={homeTarget} />
    </aside>
  )
}

/**
 * 側欄中的一個應用。其圖標有自己的轉場名稱，供視窗由它展開、再縮回它之中；
 * 開啟應用時，視窗由一份正好疊在它之上的副本展開。
 */
function RecentApp({ app, current }: { app: AppId; current: boolean }) {
  const launching = useCarriesLaunch(app, { kind: 'icon', origin: 'sidebar' })
  const icon = useAppIcon(APPS[app].icon)
  const text = useText()
  return (
    <button
      type="button"
      aria-current={current ? 'page' : undefined}
      aria-label={text.apps[app]}
      onClick={() => go({ type: 'openApp', app }, 'sidebar')}
    >
      <img src={icon} alt="" style={{ viewTransitionName: `recent-${app}`, viewTransitionClass: 'recent' }} />
      {launching && <img className="launch-copy" src={icon} alt="" style={LAUNCH_STYLE} />}
    </button>
  )
}

/** Home 圖標的九宮格座標（橫、直相同）。 */
const GRID_POSITIONS = [4, 10.25, 16.5]

/** Home：應用格。 */
function GridGlyph({ shown }: { shown: boolean }) {
  return (
    <svg viewBox="0 0 24 24" width="34" height="34" className={shown ? 'shown' : undefined} aria-hidden>
      {GRID_POSITIONS.flatMap((x) =>
        GRID_POSITIONS.map((y) => (
          <rect key={`${x}-${y}`} x={x} y={y} width="3.5" height="3.5" rx="1" fill="currentColor" />
        )),
      )}
    </svg>
  )
}

/**
 * Dashboard：一個描邊圓角方框，如 CarPlay 的圖標（車主 2026-11-11，依其照片；
 * 原本是一大兩小三塊）。大小與它互換位置的應用格相同（`GridGlyph`：24 單位中
 * 佔 16，同尺寸，隨側欄一同放大縮小）；形狀按照片像素量度繪製——照片中邊長
 * 45，線寬 5，外角圓角 10.5、內角 5.5，兩者同心。
 */
function DashboardGlyph({ shown }: { shown: boolean }) {
  // 照片的 45 像素對應格的 16 單位。
  const unit = 16 / 45
  const line = 5 * unit
  return (
    <svg
      viewBox="0 0 24 24"
      width="34"
      height="34"
      className={shown ? 'shown' : undefined}
      fill="none"
      stroke="currentColor"
      strokeWidth={line}
      aria-hidden
    >
      <rect x={4 + line / 2} y={4 + line / 2} width={16 - line} height={16 - line} rx={(10.5 - 2.5) * unit} />
    </svg>
  )
}

/** 返回貨車：貨車車頭正面（自家圖標，非 CarPlay 的汽車）。 */
function TruckGlyph() {
  return (
    <svg
      viewBox="0 0 24 24"
      width="36"
      height="36"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinejoin="round"
      strokeLinecap="round"
      aria-hidden
    >
      <path d="M6.5 3.5h11a2 2 0 0 1 2 2V17h-15V5.5a2 2 0 0 1 2-2Z" />
      <path d="M7 6.5h10v4.5H7Z" />
      <path d="M7.5 14h1.5M15 14h1.5" />
      <path d="M6 17v2.5h2.5V17M15.5 17v2.5H18V17" />
    </svg>
  )
}

/** 訊號格：四條由矮至高的圓角棒。 */
function SignalBars() {
  return (
    <svg viewBox="0 0 20 14" width="26" height="18" aria-hidden>
      {[0, 1, 2, 3].map((bar) => (
        <rect
          key={bar}
          x={bar * 5.5}
          y={10 - bar * 3.3}
          width="3.6"
          height={4 + bar * 3.3}
          rx="1"
          fill="currentColor"
        />
      ))}
    </svg>
  )
}
