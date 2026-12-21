import { type CSSProperties, type PointerEvent, type ReactNode, useEffect, useRef, useState } from 'react'
import { NoteGlyph, PauseGlyph, PlayGlyph } from '../music/glyphs'
import { useNowPlayingTrack } from '../../dashboard/useNowPlaying'
import { smoothThrough } from './curve'
import { useWallpapers } from '../../state/looks'
import { pickVariant, prepareWallpaper } from '../../wallpapers'
import { type Appearance, resolveAppearance } from '../../state/appearance'
import { useLook, useScreenProfile } from '../../state/hooks'
import { DASHBOARD_WIDGETS, type DashboardWidget, useCabin, useLive } from '../../state/store'
import { useText } from '../../state/text'
import { TEXT_SIZES } from '../../state/textSize'
import {
  AppearanceGlyph,
  CheckGlyph,
  ChevronGlyph,
  ClockGlyph,
  DashboardGlyph,
  NowPlayingGlyph,
  SoundGlyph,
  SunGlyph,
  WallpaperGlyph,
} from './glyphs'
import { type SettingsPage, useSettings } from './settings'
import './settings.css'
import { cabClock, EQUALIZER_BANDS, EQUALIZER_MOST, type Equalizer, isInHost, postToHost } from '../../../shared/host'

/**
 * 設定應用程式的畫面層。
 *
 * 這裡只放駕駛者自己在車機上調整的選項：外觀與文字大小、桌布、儀表板小工具、
 * 正在播放的封面顯示、聲音與等化器，以及時鐘制式。每項改動都直接寫回
 * useCabin 的 setter，因此按下或拖曳的當下便即時生效，不另設「儲存」步驟。
 * 頁面之間的去向與滑入方向由 useSettings 保管，本檔只負責把目前頁面畫出來。
 */

// ---------------------------------------------------------------------------
// 小型共用工具
// ---------------------------------------------------------------------------

/** 把數值夾在指定範圍內，滑桿與等化器換算都會用到。 */
function clamp(value: number, lowest: number, highest: number): number {
  return Math.min(highest, Math.max(lowest, value))
}

/** 組合 class 名稱：傳入的片段中，空值會被略過。 */
function cx(...parts: Array<string | false | null | undefined>): string {
  return parts.filter(Boolean).join(' ')
}

/**
 * 計算指標在某個橫向軌道上的相對位置（0 在最左、1 在最右）。
 * 軌道尚未掛載或寬度為零時回傳 null，讓呼叫端直接放棄這次拖曳。
 */
function ratioOnTrack(event: { clientX: number }, track: HTMLDivElement | null): number | null {
  const box = track?.getBoundingClientRect()
  if (!box || box.width === 0) return null
  return clamp((event.clientX - box.left) / box.width, 0, 1)
}

// ---------------------------------------------------------------------------
// 應用程式入口與頁面分派
// ---------------------------------------------------------------------------

export function SettingsApp() {
  const text = useText()
  const page = useSettings((state) => state.page)
  const went = useSettings((state) => state.went)

  // 關閉設定時清掉滑入方向：下次再打開會停留在離開前的頁面，
  // 但不應重播當時的進場動畫，而是跟隨視窗一起出現。
  useEffect(() => () => useSettings.setState({ went: 'none' }), [])

  return (
    <section className="app-panel settings-app" aria-label={text.apps.settings}>
      <div key={page} className={`settings-page went-${went}`}>
        <CurrentPage page={page} />
      </div>
    </section>
  )
}

/** 每一頁對應的元件；新增頁面時只要在這張表登記。 */
const PAGE_VIEWS: Record<SettingsPage, () => ReactNode> = {
  list: () => <ListPage />,
  appearance: () => <AppearancePage />,
  textSize: () => <TextSizePage />,
  wallpaper: () => <WallpaperPage />,
  dashboard: () => <DashboardPage />,
  nowPlaying: () => <NowPlayingPage />,
  sound: () => <SoundPage />,
  equalizer: () => <EqualizerPage />,
  dateTime: () => <DateTimePage />,
}

function CurrentPage({ page }: { page: SettingsPage }) {
  return <>{PAGE_VIEWS[page]()}</>
}

/**
 * 目前外觀模式實際要求顯示的是淺色還是深色。
 * 自動模式會參考遊戲內時間與近光燈狀態；桌布若只有單一變體，
 * 之後可能再覆蓋這個結果，所以這裡回傳的是「想要的外觀」。
 */
function useEffectiveAppearance(): Appearance {
  const mode = useCabin((state) => state.appearanceMode)
  const gameTime = useLive((state) => (state.telemetry ? cabClock(state.telemetry, state.clockShift) : null))
  const lowBeam = useLive((state) => state.telemetry?.lowBeam ?? false)
  return resolveAppearance(mode, { gameTime, lowBeam })
}

// ---------------------------------------------------------------------------
// 頁面骨架：捲動區、頂欄、群組卡片與各式列
// ---------------------------------------------------------------------------

/** 清單頁大標題被捲到頂欄下方所需的捲動距離（與 settings.css 的大標題高度對應）。 */
const LARGE_TITLE_SCROLL = 56

interface ScaffoldProps {
  title: string
  /** 清單頁的版式：大標題在內容頂部，頂欄的小標題捲動後才接手，且沒有返回鍵。 */
  list?: boolean
  children: ReactNode
}

/**
 * 每一頁共用的外框：內容在下方捲動，頂欄浮在上方放返回鍵與標題。
 * 捲動後頂欄加上 scrolled 樣式，讓滑到欄下的內容淡出並模糊。
 */
function Scaffold({ title, list = false, children }: ScaffoldProps) {
  const text = useText()
  const back = useSettings((state) => state.back)
  const [scrolled, setScrolled] = useState(false)
  const [largeTitleHidden, setLargeTitleHidden] = useState(false)

  const handleScroll = (event: { currentTarget: HTMLDivElement }) => {
    const offset = event.currentTarget.scrollTop
    setScrolled(offset > 0)
    setLargeTitleHidden(offset > LARGE_TITLE_SCROLL)
  }

  // 子頁面的頂欄標題恆常顯示；清單頁則等大標題捲走後才顯示。
  const barTitleShown = !list || largeTitleHidden

  return (
    <>
      <div className={cx('settings-scroll', list && 'list')} onScroll={handleScroll}>
        {list && <h1 className="settings-large-title">{title}</h1>}
        {children}
      </div>
      <header className={cx('settings-bar', scrolled && 'scrolled')}>
        {!list && (
          <button type="button" className="settings-back" aria-label={text.settings.back} onClick={back}>
            <ChevronGlyph back />
          </button>
        )}
        <div className={cx('settings-bar-title', barTitleShown && 'shown')}>{title}</div>
      </header>
    </>
  )
}

interface SectionProps {
  header?: string
  footer?: string
  children: ReactNode
}

/** 一組設定的容器：可選的組別標題、內縮圓角卡片，以及卡片下方的說明文字。 */
function Section({ header, footer, children }: SectionProps) {
  return (
    <div className="settings-group">
      {header && <h2 className="settings-group-header">{header}</h2>}
      <div className="settings-card">{children}</div>
      {footer && <p className="settings-group-footer">{footer}</p>}
    </div>
  )
}

interface RowHeadingProps {
  label: string
  /** 彩色圖磚的底色；有圖磚的列（清單頁）才需要連同 icon 一起傳入。 */
  tile?: string
  icon?: ReactNode
}

/** 列的開頭部分：可選的彩色圖磚加上標籤文字。 */
function RowHeading({ label, tile, icon }: RowHeadingProps) {
  return (
    <>
      {tile && (
        <span className="settings-tile" style={{ background: tile } as CSSProperties}>
          {icon}
        </span>
      )}
      <span className="settings-label">{label}</span>
    </>
  )
}

interface EntryRowProps extends RowHeadingProps {
  /** 右側的灰色現值文字，沒有現值可顯示時省略。 */
  value?: string
  onOpen: () => void
}

/** 按下去會前往另一頁的列：標籤、可選現值，以及最右邊的箭嘴。 */
function EntryRow({ label, tile, icon, value, onOpen }: EntryRowProps) {
  return (
    <button type="button" className={cx('settings-row', tile && 'with-tile')} onClick={onOpen}>
      <RowHeading label={label} tile={tile} icon={icon} />
      {value && <span className="settings-value">{value}</span>}
      <span className="settings-chevron">
        <ChevronGlyph />
      </span>
    </button>
  )
}

interface ToggleRowProps extends RowHeadingProps {
  on: boolean
  onToggle: (on: boolean) => void
}

/**
 * 帶開關的列。整列都是按鈕（車機螢幕上目標要夠大），
 * 按下即把狀態反轉後交給 onToggle 保存。
 */
function ToggleRow({ label, tile, icon, on, onToggle }: ToggleRowProps) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={on}
      className={cx('settings-row', tile && 'with-tile')}
      onClick={() => onToggle(!on)}
    >
      <RowHeading label={label} tile={tile} icon={icon} />
      <span className={cx('apple-switch', on && 'on')} aria-hidden>
        <span className="apple-switch-thumb" />
      </span>
    </button>
  )
}

interface ChoiceRowProps {
  label: string
  on: boolean
  onPick: () => void
}

/** 單選列：被選中的那列右邊出現藍色剔號。 */
function ChoiceRow({ label, on, onPick }: ChoiceRowProps) {
  return (
    <button type="button" role="radio" aria-checked={on} className="settings-row" onClick={onPick}>
      <span className="settings-label">{label}</span>
      {on && (
        <span className="settings-check">
          <CheckGlyph />
        </span>
      )}
    </button>
  )
}

// ---------------------------------------------------------------------------
// 清單頁
// ---------------------------------------------------------------------------

interface ListEntry {
  key: string
  tile: string
  icon: ReactNode
  label: string
  value?: string
  target: SettingsPage
}

/** 設定首頁：四組入口列，外觀列右邊會顯示目前模式或實際生效的外觀。 */
function ListPage() {
  const text = useText()
  const open = useSettings((state) => state.open)
  const mode = useCabin((state) => state.appearanceMode)
  const effective = useEffectiveAppearance()

  const sections: ListEntry[][] = [
    [
      {
        key: 'appearance',
        tile: 'var(--apple-blue)',
        icon: <AppearanceGlyph />,
        label: text.settings.appearance,
        value: mode === 'auto' ? text.settings.automatic : text.settings[effective],
        target: 'appearance',
      },
      {
        key: 'wallpaper',
        tile: 'var(--apple-cyan)',
        icon: <WallpaperGlyph />,
        label: text.settings.wallpaper,
        target: 'wallpaper',
      },
    ],
    [
      {
        key: 'dashboard',
        tile: 'var(--apple-indigo)',
        icon: <DashboardGlyph />,
        label: text.settings.dashboard,
        target: 'dashboard',
      },
      {
        key: 'nowPlaying',
        tile: 'var(--apple-pink)',
        icon: <NowPlayingGlyph />,
        label: text.nowPlaying,
        target: 'nowPlaying',
      },
    ],
    [
      {
        key: 'sound',
        tile: 'var(--apple-red)',
        icon: <SoundGlyph />,
        label: text.settings.sound,
        target: 'sound',
      },
    ],
    [
      {
        key: 'dateTime',
        tile: 'var(--apple-gray)',
        icon: <ClockGlyph />,
        label: text.settings.dateTime,
        target: 'dateTime',
      },
    ],
  ]

  return (
    <Scaffold title={text.apps.settings} list>
      {sections.map((entries, index) => (
        <Section key={index}>
          {entries.map((entry) => (
            <EntryRow
              key={entry.key}
              tile={entry.tile}
              icon={entry.icon}
              label={entry.label}
              value={entry.value}
              onOpen={() => open(entry.target)}
            />
          ))}
        </Section>
      ))}
    </Scaffold>
  )
}

// ---------------------------------------------------------------------------
// 日期與時間
// ---------------------------------------------------------------------------

/** 日期與時間頁：只有 24 小時制開關，關閉時全車機改以 12 小時制顯示。 */
function DateTimePage() {
  const text = useText()
  const hours24 = useCabin((state) => state.hours24)
  const setHours24 = useCabin((state) => state.setHours24)
  return (
    <Scaffold title={text.settings.dateTime}>
      <Section>
        <ToggleRow label={text.settings.hours24} on={hours24} onToggle={setHours24} />
      </Section>
    </Scaffold>
  )
}

// ---------------------------------------------------------------------------
// 外觀（含亮度與文字大小入口）
// ---------------------------------------------------------------------------

const APPEARANCE_OPTIONS = ['light', 'dark'] as const

/**
 * 外觀頁：淺色／深色各一張小預覽圖可直接點選，自動模式以開關控制；
 * 其下是亮度滑桿、文字大小入口、減少透明度，以及（螢幕有原廠條時）
 * 車輛狀態條的自動顯示開關。
 */
function AppearancePage() {
  const text = useText()
  const open = useSettings((state) => state.open)
  const mode = useCabin((state) => state.appearanceMode)
  const setMode = useCabin((state) => state.setAppearanceMode)
  const effective = useEffectiveAppearance()
  const reduceTransparency = useCabin((state) => state.reduceTransparency)
  const setReduceTransparency = useCabin((state) => state.setReduceTransparency)
  // 車輛狀態條只在螢幕本身帶有原廠條時才有意義。
  const hasVehicleBar = useScreenProfile().oemStrip !== null
  const oemMode = useCabin((state) => state.oemMode)
  const chooseOemMode = useCabin((state) => state.chooseOemMode)

  return (
    <Scaffold title={text.settings.appearance}>
      <Section footer={text.settings.automaticFooter}>
        <div className="appearance-choices">
          {APPEARANCE_OPTIONS.map((option) => {
            const selected = effective === option
            return (
              <button
                key={option}
                type="button"
                className="appearance-choice"
                aria-pressed={selected}
                onClick={() => setMode(option)}
              >
                <AppearancePreview appearance={option} />
                <span className="appearance-name">{text.settings[option]}</span>
                <span className={cx('settings-radio', selected && 'on')}>{selected && <CheckGlyph />}</span>
              </button>
            )
          })}
        </div>
        <ToggleRow
          label={text.settings.automatic}
          on={mode === 'auto'}
          // 關掉自動時，保留自動模式此刻正顯示的外觀，不跳變。
          onToggle={(on) => setMode(on ? 'auto' : effective)}
        />
      </Section>
      <Section header={text.settings.brightness}>
        <BrightnessControl />
      </Section>
      <Section>
        <EntryRow label={text.settings.textSize} onOpen={() => open('textSize')} />
        <ToggleRow label={text.settings.reduceTransparency} on={reduceTransparency} onToggle={setReduceTransparency} />
      </Section>
      {hasVehicleBar && (
        <Section footer={text.settings.vehicleBarFooter}>
          <ToggleRow
            label={text.settings.vehicleBar}
            on={oemMode === 'auto'}
            onToggle={(on) => chooseOemMode(on ? 'auto' : 'off')}
          />
        </Section>
      )}
    </Scaffold>
  )
}

/** 外觀選項的小預覽圖：桌布底色、側欄，以及儀表板小工具的示意方塊。 */
function AppearancePreview({ appearance }: { appearance: Appearance }) {
  return (
    <span className={`screen-picture ${appearance}`} aria-hidden>
      <span className="screen-picture-sidebar" />
      <span className="screen-picture-widget large" />
      <span className="screen-picture-widget" />
      <span className="screen-picture-widget" />
    </span>
  )
}

/**
 * 亮度滑桿：小太陽與大太陽之間的一條軌道，可點按跳到該位置，也可拖曳。
 * 亮度值（0 至 1）即時寫回 store，由主機端縮放整個螢幕的光度。
 */
function BrightnessControl() {
  const text = useText()
  const level = useCabin((state) => state.brightness)
  const setLevel = useCabin((state) => state.setBrightness)
  const trackRef = useRef<HTMLDivElement>(null)
  const [held, setHeld] = useState(false)

  const followPointer = (event: PointerEvent) => {
    const ratio = ratioOnTrack(event, trackRef.current)
    if (ratio !== null) setLevel(ratio)
  }

  const position = `${level * 100}%`

  return (
    <div className="text-size-row">
      <span className="brightness-sun">
        <SunGlyph />
      </span>
      <div
        ref={trackRef}
        className={cx('text-size-track', held && 'dragging')}
        data-own-drag
        role="slider"
        aria-label={text.settings.brightness}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={Math.round(level * 100)}
        onPointerDown={(event) => {
          event.currentTarget.setPointerCapture(event.pointerId)
          setHeld(true)
          followPointer(event)
        }}
        onPointerMove={(event) => {
          if (held) followPointer(event)
        }}
        onPointerUp={() => setHeld(false)}
        onPointerCancel={() => setHeld(false)}
      >
        <span className="text-size-line" />
        <span className="brightness-fill" style={{ width: position }} />
        <span className="text-size-thumb" style={{ left: position }} />
      </div>
      <span className="brightness-sun">
        <SunGlyph large />
      </span>
    </div>
  )
}

// ---------------------------------------------------------------------------
// 文字大小
// ---------------------------------------------------------------------------

/** 文字大小頁：上方說明文字本身就以所選大小呈現，下方是九段刻度的滑桿。 */
function TextSizePage() {
  const text = useText()
  return (
    <Scaffold title={text.settings.textSize}>
      <p className="text-size-about">{text.settings.textSizeAbout}</p>
      <Section>
        <TextSizeControl />
      </Section>
    </Scaffold>
  )
}

/**
 * 文字大小滑桿：軌道上每段有一個刻度，拖曳時圓鈕跟隨手指，
 * 經過哪一段就即時切換到哪一段，放手後停在最近的刻度上。
 */
function TextSizeControl() {
  const text = useText()
  const step = useCabin((state) => state.textSize)
  const setStep = useCabin((state) => state.setTextSize)
  const trackRef = useRef<HTMLDivElement>(null)
  // 拖曳中手指在軌道上的比例（0 至 1）；沒有在拖曳時為 null，圓鈕回到刻度位置。
  const [dragRatio, setDragRatio] = useState<number | null>(null)
  const lastStep = TEXT_SIZES.length - 1

  const followPointer = (event: PointerEvent) => {
    const ratio = ratioOnTrack(event, trackRef.current)
    if (ratio === null) return
    setDragRatio(ratio)
    const nearest = Math.round(ratio * lastStep)
    if (nearest !== step) setStep(nearest)
  }

  const stepPosition = (index: number) => `${(index / lastStep) * 100}%`
  const thumbPosition = dragRatio === null ? stepPosition(step) : `${dragRatio * 100}%`

  return (
    <div className="text-size-row">
      <span className="text-size-a small" aria-hidden>
        A
      </span>
      <div
        ref={trackRef}
        className={cx('text-size-track', dragRatio !== null && 'dragging')}
        data-own-drag
        role="slider"
        aria-label={text.settings.textSize}
        aria-valuemin={0}
        aria-valuemax={lastStep}
        aria-valuenow={step}
        onPointerDown={(event) => {
          event.currentTarget.setPointerCapture(event.pointerId)
          followPointer(event)
        }}
        onPointerMove={(event) => {
          if (dragRatio !== null) followPointer(event)
        }}
        onPointerUp={() => setDragRatio(null)}
        onPointerCancel={() => setDragRatio(null)}
      >
        <span className="text-size-line" />
        {TEXT_SIZES.map((_, index) => (
          <span key={index} className="text-size-tick" style={{ left: stepPosition(index) }} />
        ))}
        <span className="text-size-thumb" style={{ left: thumbPosition }} />
      </div>
      <span className="text-size-a large" aria-hidden>
        A
      </span>
    </div>
  )
}

// ---------------------------------------------------------------------------
// 桌布
// ---------------------------------------------------------------------------

/** 桌布頁：所有桌布以縮圖格列出，按下即換上，並依目前外觀挑選對應變體。 */
function WallpaperPage() {
  const text = useText()
  const wallpaperId = useCabin((state) => state.wallpaperId)
  const setWallpaper = useCabin((state) => state.setWallpaper)
  const wallpapers = useWallpapers()
  const { appearance } = useLook()

  return (
    <Scaffold title={text.settings.wallpaper}>
      <Section>
        <div className="wallpaper-choices">
          {wallpapers.map((wallpaper) => (
            <button
              key={wallpaper.id}
              type="button"
              className="wallpaper-choice"
              aria-pressed={wallpaper.id === wallpaperId}
              onClick={() => setWallpaper(wallpaper.id)}
            >
              <WallpaperThumbnail src={pickVariant(wallpaper, appearance).src} />
              <span className="wallpaper-name">{wallpaper.name}</span>
            </button>
          ))}
        </div>
      </Section>
    </Scaffold>
  )
}

/** 縮圖的製作寬度：約為螢幕上顯示寬度的兩倍，確保清晰又不浪費解碼。 */
const THUMBNAIL_WIDTH = 600

/**
 * 已製作好的縮圖快取（來源路徑 → 製作中的 Promise）。
 * 桌布原圖可達 4000 像素寬，每張只縮一次，之後進出頁面直接重用。
 */
const thumbnailCache = new Map<string, Promise<string>>()

function requestThumbnail(src: string): Promise<string> {
  const cached = thumbnailCache.get(src)
  if (cached) return cached
  // 製作失敗時退回原圖，至少畫面仍有圖可看。
  const pending = prepareWallpaper(src, THUMBNAIL_WIDTH, (THUMBNAIL_WIDTH * 9) / 16).catch(() => src)
  thumbnailCache.set(src, pending)
  return pending
}

function WallpaperThumbnail({ src }: { src: string }) {
  const [thumbnail, setThumbnail] = useState<string | null>(null)

  useEffect(() => {
    let stillMounted = true
    void requestThumbnail(src).then((url) => {
      if (stillMounted) setThumbnail(url)
    })
    return () => {
      stillMounted = false
    }
  }, [src])

  return thumbnail ? <img src={thumbnail} alt="" /> : <span className="wallpaper-thumbnail-empty" />
}

// ---------------------------------------------------------------------------
// 儀表板
// ---------------------------------------------------------------------------

/**
 * 儀表板頁：逐個開關決定哪些小工具出現（導航指示在有路線時恆常顯示），
 * 以及行駛中地圖是否放大填滿畫面。
 */
function DashboardPage() {
  const text = useText()
  const widgets = useCabin((state) => state.dashboardWidgets)
  const setWidget = useCabin((state) => state.setDashboardWidget)
  const mapGrows = useCabin((state) => state.mapGrows)
  const setMapGrows = useCabin((state) => state.setMapGrows)

  const widgetNames: Record<DashboardWidget, string> = {
    nowPlaying: text.nowPlaying,
    destination: text.destination,
  }

  return (
    <Scaffold title={text.settings.dashboard}>
      <Section header={text.settings.widgets}>
        {DASHBOARD_WIDGETS.map((widget) => (
          <ToggleRow
            key={widget}
            label={widgetNames[widget]}
            on={widgets[widget]}
            onToggle={(on) => setWidget(widget, on)}
          />
        ))}
      </Section>
      <Section footer={text.settings.mapWhileDrivingFooter}>
        <ToggleRow label={text.settings.mapWhileDriving} on={mapGrows} onToggle={setMapGrows} />
      </Section>
    </Scaffold>
  )
}

// ---------------------------------------------------------------------------
// 正在播放
// ---------------------------------------------------------------------------

/** 正在播放頁：是否在正在播放與音樂畫面顯示專輯封面。 */
function NowPlayingPage() {
  const text = useText()
  const albumArt = useCabin((state) => state.albumArt)
  const setAlbumArt = useCabin((state) => state.setAlbumArt)
  return (
    <Scaffold title={text.nowPlaying}>
      <Section>
        <ToggleRow label={text.settings.showAlbumArt} on={albumArt} onToggle={setAlbumArt} />
      </Section>
    </Scaffold>
  )
}

// ---------------------------------------------------------------------------
// 聲音與等化器
// ---------------------------------------------------------------------------

/** 聲音頁：目前只有等化器入口，右邊顯示現行是推薦還是自訂曲線。 */
function SoundPage() {
  const text = useText()
  const open = useSettings((state) => state.open)
  const custom = useCabin((state) => state.equalizerCustom)
  return (
    <Scaffold title={text.settings.sound}>
      <Section>
        <EntryRow
          label={text.settings.equalizer}
          value={custom ? text.settings.custom : text.settings.recommended}
          onOpen={() => open('equalizer')}
        />
      </Section>
    </Scaffold>
  )
}

/**
 * 等化器頁：推薦（喇叭原廠調音）與自訂（駕駛者自己的曲線，選回推薦時仍保留）
 * 二選一；中間放正在播放的曲目方便即時試聽，下方是三頻段曲線圖；
 * 最後是把自訂曲線重設回平坦的按鈕。
 */
function EqualizerPage() {
  const text = useText()
  const custom = useCabin((state) => state.equalizerCustom)
  const curve = useCabin((state) => state.equalizer)
  const choose = useCabin((state) => state.chooseEqualizer)
  const reset = useCabin((state) => state.resetEqualizer)
  const isFlat = EQUALIZER_BANDS.every((band) => curve[band] === 0)

  // 頁面開啟期間請主機送來音樂頻譜，給曲線圖底下的波形使用；離開時關掉。
  useEffect(() => {
    if (!isInHost()) return
    postToHost({ type: 'spectrum', on: true })
    return () => postToHost({ type: 'spectrum', on: false })
  }, [])

  return (
    <Scaffold title={text.settings.equalizer}>
      <Section footer={text.settings.equalizerFooter}>
        <ChoiceRow label={text.settings.recommended} on={!custom} onPick={() => choose(false)} />
        <ChoiceRow label={text.settings.custom} on={custom} onPick={() => choose(true)} />
      </Section>
      <Section>
        <PlayingTrackRow />
        {/* 圖表自成一格：卡片的分隔線畫在各列之前，SVG 本身接不了那條線。 */}
        <div>
          <EqualizerGraph />
        </div>
      </Section>
      <Section>
        <button type="button" className="settings-row settings-action" disabled={!custom || isFlat} onClick={reset}>
          {text.settings.resetEqualizer}
        </button>
      </Section>
    </Scaffold>
  )
}

/**
 * 等化器頁頂部的試聽列：顯示正在播放曲目的封面、歌名與演出者，
 * 右邊按鈕可播放或暫停；沒有曲目時封面留空、按鈕停用。
 * 封面同樣受「顯示專輯封面」設定控制。
 */
function PlayingTrackRow() {
  const text = useText()
  const track = useNowPlayingTrack()
  const albumArt = useCabin((state) => state.albumArt)
  const cover = albumArt ? (track?.artwork ?? null) : null

  return (
    <div className="eq-track">
      <span className="eq-track-art">{cover ? <img src={cover} alt="" /> : track && <NoteGlyph size={32} />}</span>
      <span className="eq-track-lines">
        {track && <span className="eq-track-title">{track.title}</span>}
        {track && <span className="eq-track-by">{track.by}</span>}
      </span>
      <button
        type="button"
        className="eq-track-play"
        aria-label={track?.playing ? text.pause : text.play}
        disabled={!track?.playPause}
        onClick={() => track?.playPause?.()}
      >
        {track?.playing ? <PauseGlyph size={34} /> : <PlayGlyph size={34} />}
      </button>
    </div>
  )
}

// ---------------------------------------------------------------------------
// 等化器曲線圖
// ---------------------------------------------------------------------------

/**
 * 圖表的座標系（SVG 內部單位）：總寬高，以及曲線可上下移動的範圍。
 * 0 dB 在範圍正中，±EQUALIZER_MOST 分別貼近上、下邊界。
 */
const EQ_VIEW = { width: 600, height: 300, curveTop: 24, curveBottom: 236 }

/** 三個頻段在圖表橫軸上的位置：低、中、高均勻分布。 */
const BAND_X: Record<keyof Equalizer, number> = { bass: 100, mid: 300, treble: 500 }

const EQ_MIDDLE_Y = (EQ_VIEW.curveTop + EQ_VIEW.curveBottom) / 2
const EQ_HALF_SPAN = (EQ_VIEW.curveBottom - EQ_VIEW.curveTop) / 2

/** 把某個 dB 值換算成圖表上的 y 座標（dB 越高，y 越小）。 */
function yForDb(db: number): number {
  return EQ_MIDDLE_Y - (db / EQUALIZER_MOST) * EQ_HALF_SPAN
}

/** 把圖表上的 y 座標換算回整數 dB，並夾在允許範圍內。 */
function dbForY(y: number): number {
  const raw = Math.round(((EQ_MIDDLE_Y - y) / EQ_HALF_SPAN) * EQUALIZER_MOST)
  return clamp(raw, -EQUALIZER_MOST, EQUALIZER_MOST)
}

/** 圖表橫向分成三等份，指標落在哪一份就調整哪個頻段。 */
function bandForX(x: number): keyof Equalizer {
  if (x < EQ_VIEW.width / 3) return 'bass'
  if (x < (2 * EQ_VIEW.width) / 3) return 'mid'
  return 'treble'
}

/** 依目前曲線組出平滑線要經過的點：兩端延伸至圖表邊緣，高度跟隨最近的頻段。 */
function curvePoints(curve: Equalizer): Array<[number, number]> {
  return [
    [0, yForDb(curve.bass)],
    ...EQUALIZER_BANDS.map((band): [number, number] => [BAND_X[band], yForDb(curve[band])]),
    [EQ_VIEW.width, yForDb(curve.treble)],
  ]
}

const FLAT_CURVE: Equalizer = { bass: 0, mid: 0, treble: 0 }

/**
 * 三頻段曲線圖：每個頻段有一條虛線直貫圖表，中間頻段的欄位另有漸層底色；
 * 音樂波形沿中線起伏，自訂模式下另有一條平滑曲線穿過三個頻段點。
 * 在任一頻段的三分之一區域內上下拖曳即可調整該頻段（整數 dB），
 * 一旦動手調整便自動切換為自訂模式。
 */
function EqualizerGraph() {
  const text = useText()
  const custom = useCabin((state) => state.equalizerCustom)
  const curve = useCabin((state) => state.equalizer)
  const setBand = useCabin((state) => state.setEqualizerBand)
  const svgRef = useRef<SVGSVGElement>(null)
  const [draggingBand, setDraggingBand] = useState<keyof Equalizer | null>(null)

  /** 把螢幕座標換算成圖表座標；圖表尚未掛載時回傳 null。 */
  const toGraphPoint = (event: { clientX: number; clientY: number }) => {
    const inverse = svgRef.current?.getScreenCTM()?.inverse()
    if (!inverse) return null
    return new DOMPoint(event.clientX, event.clientY).matrixTransform(inverse)
  }

  const applyDrag = (band: keyof Equalizer, event: PointerEvent) => {
    const point = toGraphPoint(event)
    if (!point) return
    const db = dbForY(point.y)
    // 數值沒變且已在自訂模式時不重複寫入；推薦模式下則要寫入以切換模式。
    if (db !== curve[band] || !custom) setBand(band, db)
  }

  // 推薦模式下圖表只呈現平坦曲線，自訂曲線留待切回自訂時再顯示。
  const displayed = custom ? curve : FLAT_CURVE

  const bandNames: Record<keyof Equalizer, string> = {
    bass: text.settings.low,
    mid: text.settings.mid,
    treble: text.settings.high,
  }

  return (
    <svg
      ref={svgRef}
      className={cx('eq-graph', draggingBand && 'dragging')}
      viewBox={`0 0 ${EQ_VIEW.width} ${EQ_VIEW.height}`}
      role="group"
      aria-label={text.settings.equalizer}
      // 標記為自有拖曳：頁面的拖曳捲動要避開這裡。
      data-own-drag
      onPointerDown={(event) => {
        const point = toGraphPoint(event)
        if (!point) return
        const band = bandForX(point.x)
        event.currentTarget.setPointerCapture(event.pointerId)
        setDraggingBand(band)
        applyDrag(band, event)
      }}
      onPointerMove={(event) => {
        if (draggingBand) applyDrag(draggingBand, event)
      }}
      onPointerUp={() => setDraggingBand(null)}
      onPointerCancel={() => setDraggingBand(null)}
    >
      <defs>
        <linearGradient id="eq-middle-column" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" className="eq-column-edge" />
          <stop offset="0.5" className="eq-column-middle" />
          <stop offset="1" className="eq-column-edge" />
        </linearGradient>
      </defs>
      <rect x={200} y={0} width={200} height={EQ_VIEW.curveBottom + 14} fill="url(#eq-middle-column)" />
      {EQUALIZER_BANDS.map((band) => (
        <line
          key={band}
          className="eq-band-line"
          x1={BAND_X[band]}
          x2={BAND_X[band]}
          y1={8}
          y2={EQ_VIEW.curveBottom + 6}
        />
      ))}
      <SpectrumWaveform />
      {custom && (
        <>
          <path className="eq-curve" d={smoothThrough(curvePoints(displayed))} />
          {EQUALIZER_BANDS.map((band) => (
            <circle
              key={band}
              className={cx('eq-point', draggingBand === band && 'dragged')}
              cx={BAND_X[band]}
              cy={yForDb(curve[band])}
              r={14}
              role="slider"
              aria-label={bandNames[band]}
              aria-valuemin={-EQUALIZER_MOST}
              aria-valuemax={EQUALIZER_MOST}
              aria-valuenow={curve[band]}
            />
          ))}
        </>
      )}
      {EQUALIZER_BANDS.map((band) => (
        <text key={band} className="eq-band-name" x={BAND_X[band]} y={EQ_VIEW.height - 16}>
          {bandNames[band]}
        </text>
      ))}
    </svg>
  )
}

/** 波形的柱數、柱的粗細，以及最響時柱子向中線上下伸展的距離。 */
const WAVEFORM = { bars: 48, reach: 84, thickness: 6 }

/**
 * 曲線底下的音樂波形：一排沿中線排列的圓頭柱，左邊對應低頻、右邊對應高頻，
 * 高度隨該段頻譜的響度上下伸縮；沒有音樂時柱子縮回一列小點。
 */
function SpectrumWaveform() {
  const spectrum = useLive((state) => state.spectrum)
  const spacing = (EQ_VIEW.width - 2 * WAVEFORM.thickness) / (WAVEFORM.bars - 1)
  const centreY = yForDb(0)

  return (
    <g className="eq-waveform">
      {Array.from({ length: WAVEFORM.bars }, (_, index) => {
        const loudness = clamp((spectrum[index] ?? 0) / 255, 0, 1)
        const barHeight = WAVEFORM.thickness + loudness * 2 * WAVEFORM.reach
        return (
          <rect
            key={index}
            x={WAVEFORM.thickness / 2 + index * spacing}
            y={centreY - barHeight / 2}
            width={WAVEFORM.thickness}
            height={barHeight}
            rx={WAVEFORM.thickness / 2}
          />
        )
      })}
    </g>
  )
}
