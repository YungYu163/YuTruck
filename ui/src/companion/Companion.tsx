import {
  type ComponentType,
  type CSSProperties,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
  type RefObject,
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from 'react'
import { type SignedIn, useAskOnce, useSignedIn } from './accounts'
import { appVersion, call, PREVIEW_TUTORIAL } from './bridge'
import { BRAND } from './brand'
import { recordDiagnosticError } from './diagnostics'
import { FILES_BASE, useCustomizations } from './customize'
import { useGameStopped } from './gameStopped'
import { useKeyName } from './keys'
import { type MapProgress, useMapProgress } from './mapProgress'
import { Onboarding } from './onboarding/Onboarding'
import { chosenLanguage, percent, type Words, wordsFor } from './onboarding/words'
import { About } from './pages/About'
import { Accounts } from './pages/Accounts'
import { Controls } from './pages/Controls'
import { Customize } from './pages/Customize'
import { FinishUpdate } from './pages/FinishUpdate'
import { GameStoppedSheet } from './pages/GameStoppedSheet'
import { useHeldKey } from './pages/heldKey'
import { LanguageSheet } from './pages/LanguageSheet'
import { Lesson, TouchLayer } from './pages/Lesson'
import { MapPage } from './pages/MapPage'
import { PageBoundary } from './pages/PageBoundary'
import { type PageProps, screenState } from './pages/page'
import { ScreenPage } from './pages/ScreenPage'
import { Setup } from './pages/Setup'
import { Support } from './pages/Support'
import { Launch, TourCard } from './pages/Tour'
import { UninstallSheet } from './pages/UninstallSheet'
import { companionWords, type ResolvedCompanionWords, type SectionId } from './pages/words'
import { n, RoomText, WordsContext } from './room/room'
import { GLOW, type Screen, ScreenContext } from './room/screen'
import { type Banner, GlassCursor, type Pose, TruckScreen } from './room/TruckScreen'
import { useDemo } from './room/useDemo'
import { defaultMapAddress, GAME_KINDS, GAME_SHORT_NAMES, type GameCheck, type SetupState, setupState } from './setup'
import { type HostStatus, useHostFreshness, useHostStatus } from './useHostStatus'
import { DEFAULT_KEY, type SettingsState, useSettings } from './useSettings'
import { WindowChrome } from './YestWindow'
import './room/room.css'
import './companion.css'
import './shell.css'

/**
 * 陪伴視窗外殼：等主機交回設定狀態後，決定走首次設定、教學或分區房間。
 * 左欄導覽、中欄分區頁、右側平板預覽；階段、姿勢、光暈與轉場時序按既定排版保留，
 * 視窗開啟流程不改。文案來自既有語言系統，不新增文案鍵；載入提示沿用原有中文。
 */

// 左欄分組次序即導覽與教學巡覽的共同次序，不要分開維護兩份。
const NAV_GROUPS: SectionId[][] = [
  ['screen', 'controls', 'customize'],
  ['accounts', 'map'],
  ['setup', 'about'],
  ['support'],
]
const TOUR_SEQUENCE = NAV_GROUPS.flat()

const PAGE_BY_SECTION: Record<SectionId, ComponentType<PageProps>> = {
  screen: ScreenPage,
  controls: Controls,
  customize: Customize,
  accounts: Accounts,
  map: MapPage,
  setup: Setup,
  about: About,
  support: Support,
}

// 每個分區在房間背景投下的光暈色，隨目前分區切換。
const GLOW_BY_SECTION: Record<SectionId, string> = {
  screen: GLOW.home,
  controls: GLOW.home,
  customize: GLOW.home,
  accounts: GLOW.youtube,
  map: GLOW.maps,
  setup: GLOW.scan,
  about: GLOW.dashboard,
  support: GLOW.home,
}

type RoomPhase = 'lesson' | 'tour' | 'launch' | 'room'

// 平板在各階段的停靠姿勢：教學時正對玩家，其餘退到右側。
const POSE_BY_PHASE: Record<RoomPhase, Pose> = { lesson: 'full', tour: 'aside', launch: 'final', room: 'aside' }

// 各段等待時間集中列明，調整節奏時只改這裡。
const SETUP_WAIT_MS = 15_000
const SECTION_LEAVE_MS = 220
const DIVE_WINDOW_MS = 1300
const POSE_TIMER_MS = 150
const ROUTE_DEDUPE_MS = 500
const POWER_CYCLE_GAP_MS = 450

export function Companion() {
  const status = useHostStatus()
  const settings = useSettings()
  const [tutorial, setTutorial] = useState<'lesson' | 'launch' | null>(PREVIEW_TUTORIAL)
  const [gameStopped, closeGameStopped] = useGameStopped(status)
  const { setup, setSetup, setupError, retrySetup } = useSetupGate()

  useRevealWhenReady(setup !== null || setupError !== null)

  if (!setup) {
    return (
      <WindowChrome>
        <LoadGate error={setupError} onRetry={retrySetup} />
      </WindowChrome>
    )
  }

  // 遊戲停止提示可疊在首次設定與房間之上，兩邊共用同一份。
  const over = gameStopped && (
    <GameStoppedSheet
      cw={companionWords(chosenLanguage(settings.settings?.language, setup.language))}
      close={closeGameStopped}
    />
  )

  if (!setup.finished && !tutorial) {
    const onboarded = (start: 'lesson' | 'launch') => {
      setupState()
        .then(setSetup, () => {})
        .finally(() => setTutorial(start))
    }
    return (
      <WindowChrome>
        <Onboarding initial={setup} status={status} settings={settings} onFinished={onboarded} over={over} />
      </WindowChrome>
    )
  }

  return (
    <WindowChrome>
      <CabRoom
        setup={setup}
        refreshSetup={() => setupState().then(setSetup, recordDiagnosticError)}
        status={status}
        settings={settings}
        tutorial={tutorial}
        tutorialDone={() => {
          setTutorial(null)
          setupState().then(setSetup, () => setSetup({ ...setup, finished: true }))
        }}
        over={over}
      />
    </WindowChrome>
  )
}

// 向主機索取設定狀態並設等待上限；逾時視為無回應，由載入畫面提供重試。
function useSetupGate() {
  const [setup, setSetup] = useState<SetupState | null>(null)
  const [setupError, setSetupError] = useState<string | null>(null)
  const [attempt, setAttempt] = useState(0)

  useEffect(() => {
    let alive = true
    const timeout = new Promise<never>((_, reject) =>
      window.setTimeout(() => reject(new Error('YestPlay 主機無回應，請重試')), SETUP_WAIT_MS),
    )
    Promise.race([setupState(), timeout]).then(
      (loaded) => {
        if (!alive) return
        setSetup(loaded)
        setSetupError(null)
      },
      (failure: unknown) => {
        if (!alive) return
        recordDiagnosticError(failure)
        setSetupError(String(failure))
      },
    )
    return () => {
      alive = false
    }
  }, [attempt])

  const retrySetup = () => {
    setSetupError(null)
    setAttempt((count) => count + 1)
  }

  return { setup, setSetup, setupError, retrySetup }
}

/** 設定狀態未到之前只顯示載入字句；失敗時改顯示原因與重試按鈕。 */
function LoadGate({ error, onRetry }: { error: string | null; onRetry: () => void }) {
  return (
    <div className="cp-blank">
      {error ? (
        <div className="cp-shell-load-error">
          <p>{error}</p>
          <button type="button" className="cp-shell-retry" onClick={onRetry}>
            重試
          </button>
        </div>
      ) : (
        'YestPlay 載入中…'
      )}
    </div>
  )
}

// 首屏就緒後連等兩幀才請主機顯示視窗，並補送 focus 令鍵盤操作即時生效。
function useRevealWhenReady(ready: boolean) {
  useEffect(() => {
    if (!ready) return
    let frame = requestAnimationFrame(() => {
      frame = requestAnimationFrame(() => {
        call('companion_ready').then(
          () => window.dispatchEvent(new Event('focus')),
          (error: unknown) => console.error('The window could not be shown', error),
        )
      })
    })
    return () => cancelAnimationFrame(frame)
  }, [ready])
}

// 平板先以潛入姿勢入場，下一幀回到階段姿勢；幀遲遲不來時以計時器保底。
function useSettledPose(): boolean {
  const [settled, setSettled] = useState(false)
  useEffect(() => {
    const settle = () => setSettled(true)
    const frame = requestAnimationFrame(settle)
    const timer = window.setTimeout(settle, POSE_TIMER_MS)
    return () => {
      cancelAnimationFrame(frame)
      window.clearTimeout(timer)
    }
  }, [])
  return settled
}

// 傾斜值量化到二十分之一，微小移動不重寫 CSS 變數。
function quantizeTilt(value: number): number {
  return Math.round(value * 20) / 20
}

// 指標移動帶動平板輕微傾斜：每幀最多一次，座標換算成 -1 至 1 寫入 CSS 變數。
function usePointerTilt(root: RefObject<HTMLDivElement | null>) {
  const pendingFrame = useRef<number | null>(null)
  const lastWritten = useRef('')
  useEffect(
    () => () => {
      if (pendingFrame.current !== null) cancelAnimationFrame(pendingFrame.current)
    },
    [],
  )
  return (event: ReactPointerEvent) => {
    if (pendingFrame.current !== null) return
    const { clientX, clientY } = event
    pendingFrame.current = requestAnimationFrame(() => {
      pendingFrame.current = null
      const box = root.current?.getBoundingClientRect()
      if (!box) return
      const x = quantizeTilt(((clientX - box.left) / box.width) * 2 - 1)
      const y = quantizeTilt(((clientY - box.top) / box.height) * 2 - 1)
      const value = `${x},${y}`
      if (value === lastWritten.current) return
      lastWritten.current = value
      root.current?.style.setProperty('--tilt-x', x.toFixed(2))
      root.current?.style.setProperty('--tilt-y', y.toFixed(2))
    })
  }
}

type GlassCursorState = { x: number; y: number; pressing: boolean }

interface CabRoomProps {
  setup: SetupState
  refreshSetup: () => void
  status: HostStatus | null
  settings: SettingsState
  tutorial?: 'lesson' | 'launch' | null
  tutorialDone?: () => void
  over?: ReactNode
}

function CabRoom({ setup, refreshSetup, status, settings, tutorial = null, tutorialDone, over }: CabRoomProps) {
  const languageCode = chosenLanguage(settings.settings?.language, setup.language)
  const dictionary = wordsFor(languageCode)
  const copy = companionWords(languageCode)
  const [current, setCurrent] = useState<SectionId>('screen')
  const [sectionLeaving, setSectionLeaving] = useState(false)
  const [stage, setStage] = useState<RoomPhase>(tutorial ?? 'room')
  const settledPose = useSettledPose()
  const tabletPose: Pose = settledPose ? POSE_BY_PHASE[stage] : 'dive'
  const interactionKey = settings.settings?.interaction.key ?? DEFAULT_KEY
  const keyHeld = useHeldKey(interactionKey, settings.settings?.interaction.mode ?? 'hold', stage === 'lesson')
  const demo = useDemo()
  const [checks, setChecks] = useState<Record<string, GameCheck>>({})
  const recordCheck = useCallback(
    (dir: string, check: GameCheck) => setChecks((known) => ({ ...known, [dir]: check })),
    [],
  )
  const accountsSignedIn = useSignedIn(status)
  useAskOnce()
  const [showUninstall, setShowUninstall] = useState(false)
  const [showLanguage, setShowLanguage] = useState(false)
  const [farewell, setFarewell] = useState(false)
  const { custom, refresh: refreshCustom } = useCustomizations()
  const roomRoot = useRef<HTMLDivElement>(null)
  const handleTilt = usePointerTilt(roomRoot)
  const diveDeadline = useRef(performance.now() + DIVE_WINDOW_MS)
  const mapProgress = useMapProgress(status)
  const { send: sendToTablet } = demo

  const tablet = useTabletSync({ demo, custom, settings, status, languageCode, sectionLeaving, diveDeadline })
  const { screen, tabletOn, tabletBanner, scanActive, tabletGlow, glassCursor } = tablet

  // 切換分區先讓舊頁退場，短暫停頓後才換上新頁；退場期間不接受再切。
  const openSection = (next: SectionId) => {
    if (next === current || sectionLeaving) return
    setSectionLeaving(true)
    window.setTimeout(() => {
      setCurrent(next)
      setSectionLeaving(false)
    }, SECTION_LEAVE_MS)
  }

  // 教學巡覽沿左欄次序逐區前進，走完最後一區便進入啟動階段。
  const advanceTour = () => {
    const at = TOUR_SEQUENCE.indexOf(current)
    if (at === TOUR_SEQUENCE.length - 1) setStage('launch')
    else openSection(TOUR_SEQUENCE[at + 1])
  }

  const navVisible = stage === 'tour' || stage === 'room'
  const pageProps: PageProps = {
    status,
    settings,
    setup,
    refreshSetup,
    cw: copy,
    checks,
    mapProgress,
    checked: recordCheck,
    signedIn: accountsSignedIn,
    uninstall: () => setShowUninstall(true),
    chooseLanguage: () => setShowLanguage(true),
    custom,
    refreshCustom,
    tutorial: () => setStage('lesson'),
  }
  const ActivePage = PAGE_BY_SECTION[current]

  return (
    <div
      ref={roomRoot}
      className="ob cp"
      lang={dictionary.locale}
      data-power={tabletOn || undefined}
      data-leaving-pc={farewell || undefined}
      data-phase={stage}
      style={{ '--section-glow': GLOW_BY_SECTION[current] } as CSSProperties}
      onPointerMove={handleTilt}
    >
      {settings.error && stage === 'room' && (
        <div className="cp-shell-settings-error" role="alert">
          {settings.error}
        </div>
      )}
      <TruckScreen
        frame={demo.frame}
        ready={demo.ready}
        pose={tabletPose}
        glow={tabletGlow}
        banner={tabletBanner}
        scanning={scanActive}
      >
        <GlassCursor
          x={glassCursor?.x ?? 640}
          y={glassCursor?.y ?? 420}
          pressing={glassCursor?.pressing ?? false}
          visible={glassCursor !== null}
        />
        {stage === 'lesson' && <TouchLayer active={keyHeld} press={(at) => sendToTablet({ type: 'press', ...at })} />}
      </TruckScreen>
      <WordsContext.Provider value={{ words: dictionary, code: languageCode }}>
        <RoomText.Provider value={{ locale: dictionary.locale, back: dictionary.back }}>
          <ScreenContext.Provider value={screen}>
            {stage === 'lesson' && (
              <Lesson
                cw={copy}
                interactionKey={interactionKey}
                held={keyHeld}
                route={demo.route}
                next={() => {
                  openSection('screen')
                  setStage('tour')
                }}
              />
            )}
            {stage === 'launch' && (
              <Launch
                done={() => {
                  setStage('room')
                  tutorialDone?.()
                }}
              />
            )}
            {navVisible && (
              <SideNav
                section={current}
                open={openSection}
                cw={copy}
                words={dictionary}
                status={status}
                signedIn={accountsSignedIn}
                settings={settings}
                setup={setup}
                mapProgress={mapProgress}
              />
            )}
            {navVisible && (
              <PageBoundary
                key={current}
                title={copy.pageFailed.title}
                text={copy.pageFailed.text}
                retry={copy.pageFailed.retry}
              >
                <ActivePage {...pageProps} />
              </PageBoundary>
            )}
            {stage === 'tour' && (
              <TourCard
                cw={copy}
                section={current}
                last={current === TOUR_SEQUENCE[TOUR_SEQUENCE.length - 1]}
                next={advanceTour}
              />
            )}
            {showLanguage && (
              <LanguageSheet
                cw={copy}
                settings={settings}
                game={chosenLanguage(null, setup.language)}
                close={() => setShowLanguage(false)}
              />
            )}
            {showUninstall && (
              <UninstallSheet cw={copy} close={() => setShowUninstall(false)} farewell={() => setFarewell(true)} />
            )}
            {stage === 'room' && <FinishUpdate cw={copy} setup={setup} />}
            {over}
          </ScreenContext.Provider>
        </RoomText.Provider>
      </WordsContext.Provider>
    </div>
  )
}

// 平板預覽狀態與同步集中在此：外觀、電源、語言、地圖有變即推送，
// 並組裝分區頁共用的畫面介面；導航去重，重啟先關後開留間隔。
function useTabletSync(input: {
  demo: ReturnType<typeof useDemo>
  custom: ReturnType<typeof useCustomizations>['custom']
  settings: SettingsState
  status: HostStatus | null
  languageCode: ReturnType<typeof chosenLanguage>
  sectionLeaving: boolean
  diveDeadline: { current: number }
}) {
  const { demo, custom, settings, status, languageCode, sectionLeaving, diveDeadline } = input
  const sendToTablet = demo.send
  const [tabletOn, setTabletOn] = useState(false)
  const [tabletBanner, setTabletBanner] = useState<Banner | null>(null)
  const [scanActive, setScanActive] = useState(false)
  const [tabletGlow, setTabletGlow] = useState(GLOW.home)
  const [glassCursor, setGlassCursor] = useState<GlassCursorState | null>(null)
  const look = settings.settings?.look

  useEffect(() => {
    if (!demo.ready || !custom) return
    sendToTablet({
      type: 'looks',
      custom,
      base: FILES_BASE,
      wallpaper: look?.wallpaper ?? null,
      iconSet: look?.iconSet ?? null,
      iconStyle: look?.iconStyle ?? 'auto',
    })
  }, [demo.ready, custom, look?.wallpaper, look?.iconSet, look?.iconStyle, sendToTablet])

  const lastRoute = useRef<{ route: string; at: number } | null>(null)
  const screen: Screen = {
    send: sendToTablet,
    go: (route) => {
      const now = performance.now()
      if (lastRoute.current?.route === route && now - lastRoute.current.at < ROUTE_DEDUPE_MS) return
      lastRoute.current = { route, at: now }
      sendToTablet({ type: 'go', to: route })
    },
    locate: demo.locate,
    ready: demo.ready,
    banner: setTabletBanner,
    scan: setScanActive,
    glow: setTabletGlow,
    cursor: setGlassCursor,
    reboot: () => {
      sendToTablet({ type: 'power', on: false })
      window.setTimeout(() => sendToTablet({ type: 'power', on: true }), POWER_CYCLE_GAP_MS)
    },
    powered: tabletOn,
    leaving: sectionLeaving,
    settling: () => Math.max(0, diveDeadline.current - performance.now()),
  }

  useEffect(() => {
    if (!demo.ready || tabletOn) return
    sendToTablet({ type: 'power', on: true })
    setTabletOn(true)
  }, [demo.ready, tabletOn, sendToTablet])

  useEffect(() => {
    if (demo.ready) sendToTablet({ type: 'language', code: languageCode })
  }, [demo.ready, languageCode, sendToTablet])

  const mapAddress = defaultMapAddress(status)
  const mapKey = mapAddress ? `${mapAddress.base}#${mapAddress.built}` : ''
  useEffect(() => {
    if (mapAddress) sendToTablet({ type: 'map', base: mapAddress.base, built: mapAddress.built })
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [mapKey, demo.ready, sendToTablet])

  return { screen, tabletOn, tabletBanner, scanActive, tabletGlow, glassCursor }
}

// 左欄每列右側的目前值：沒有值得顯示的狀態時留空，不放佔位字。
function screenNavValue(state: ReturnType<typeof screenState>, cw: ResolvedCompanionWords): string {
  switch (state) {
    case 'live':
      return cw.values.on
    case 'original':
      return cw.values.off
    case 'notInCab':
      return cw.values.waiting
    case 'unsupported':
      return cw.screen.screenUnsupported
    default:
      return ''
  }
}

function accountsNavValue(signedIn: SignedIn, cw: ResolvedCompanionWords): string {
  if (signedIn.youtube === null && signedIn.spotify === null && signedIn.appleMusic === null) return ''
  return (
    [signedIn.youtube && 'YouTube', signedIn.spotify && 'Spotify', signedIn.appleMusic && 'Apple Music']
      .filter(Boolean)
      .join(', ') || cw.values.none
  )
}

function mapNavValue(
  status: HostStatus | null,
  progress: MapProgress,
  cw: ResolvedCompanionWords,
  words: Words,
): string {
  switch (status?.map.state) {
    case 'ready':
    case 'building':
      return progress.building ? percent(words, progress.shown) : cw.values.ready
    case 'waitingForGame':
    case 'waitingForMemory':
      return cw.values.waiting
    case 'failed':
    case 'notAllowed':
      return cw.values.failed
    default:
      return ''
  }
}

function gamesNavValue(setup: SetupState): string {
  return GAME_KINDS.filter((kind) => setup.games.some((game) => game.kind === kind))
    .map((kind) => GAME_SHORT_NAMES[kind])
    .join(' & ')
}

function navValues(
  cw: ResolvedCompanionWords,
  words: Words,
  status: HostStatus | null,
  signedIn: SignedIn,
  keyName: string,
  setup: SetupState,
  mapProgress: MapProgress,
  version: string,
): Record<SectionId, string> {
  return {
    screen: screenNavValue(screenState(status), cw),
    controls: keyName,
    customize: '',
    accounts: accountsNavValue(signedIn, cw),
    map: mapNavValue(status, mapProgress, cw, words),
    setup: gamesNavValue(setup),
    about: version,
    support: '',
  }
}

// 版本號向主機查詢；查詢不到時退回品牌模組的版本字串，來源不變。
function useAppVersionLabel(): string {
  const [version, setVersion] = useState('')
  useEffect(() => {
    appVersion().then(setVersion, () => setVersion(BRAND.version))
  }, [])
  return version
}

interface SideNavProps {
  section: SectionId
  open(section: SectionId): void
  cw: ResolvedCompanionWords
  words: Words
  status: HostStatus | null
  signedIn: SignedIn
  settings: SettingsState
  setup: SetupState
  mapProgress: MapProgress
}

function SideNav({ section, open, cw, words, status, signedIn, settings, setup, mapProgress }: SideNavProps) {
  const navRef = useRef<HTMLElement>(null)
  const [highlight, setHighlight] = useState<{ top: number; height: number } | null>(null)
  const version = useAppVersionLabel()
  const screenMode = screenState(status)
  const hostFreshness = useHostFreshness()
  const interactionKeyName = useKeyName(settings.settings?.interaction.key ?? DEFAULT_KEY, words)

  // 高亮膠囊跟隨目前分區列的位置與高度，切區時滑過去。
  useLayoutEffect(() => {
    const row = navRef.current?.querySelector<HTMLElement>(`[data-section="${section}"]`)
    if (row) setHighlight({ top: row.offsetTop, height: row.offsetHeight })
  }, [section])

  const valueBySection = navValues(cw, words, status, signedIn, interactionKeyName, setup, mapProgress, version)
  // 入場次序由上而下遞增；品牌列固定最先，分區列由 2 起。
  let entranceOrder = 2

  return (
    <nav ref={navRef} className="cp-list" aria-label={BRAND.name}>
      <BrandHeader cw={cw} screenMode={screenMode} hostFreshness={hostFreshness} />
      {highlight && <i className="cp-lit" style={{ top: highlight.top, height: highlight.height }} />}
      {NAV_GROUPS.map((group, groupIndex) => (
        <div key={groupIndex} className="cp-group">
          {group.map((id) => (
            <NavRow
              key={id}
              id={id}
              label={cw.sections[id]}
              value={valueBySection[id]}
              here={id === section}
              order={entranceOrder++}
              onOpen={open}
            />
          ))}
        </div>
      ))}
      <VersionCard cw={cw} order={entranceOrder++} />
    </nav>
  )
}

/** 左欄頂部：品牌標誌、標語與連線狀態；主機久未回應時改示等待秒數。 */
function BrandHeader({
  cw,
  screenMode,
  hostFreshness,
}: {
  cw: ResolvedCompanionWords
  screenMode: ReturnType<typeof screenState>
  hostFreshness: ReturnType<typeof useHostFreshness>
}) {
  return (
    <header className="cp-brand ob-in" style={n(0)}>
      <img src={BRAND.logo} alt="" />
      <span>
        <b>{BRAND.name}</b>
        <span className="cp-tagline">{cw.brand.tagline}</span>
        <span className="cp-state" data-state={screenMode}>
          <i />
          {hostFreshness.freshness === 'stale'
            ? `主機無回應${hostFreshness.ageSeconds ? ` ${hostFreshness.ageSeconds}s` : ''}`
            : cw.state[screenMode]}
        </span>
      </span>
    </header>
  )
}

/** 左欄單列：分區名稱加目前值，整列可按。 */
function NavRow({
  id,
  label,
  value,
  here,
  order,
  onOpen,
}: {
  id: SectionId
  label: string
  value: string
  here: boolean
  order: number
  onOpen(section: SectionId): void
}) {
  return (
    <button
      type="button"
      className="cp-row ob-in"
      style={n(order)}
      data-section={id}
      data-here={here || undefined}
      onClick={() => onOpen(id)}
    >
      <b>{label}</b>
      <span>{value}</span>
    </button>
  )
}

/** 左欄底部的版本卡：版本字串沿用品牌模組來源，不在此寫死。 */
function VersionCard({ cw, order }: { cw: ResolvedCompanionWords; order: number }) {
  return (
    <footer className="cp-fork ob-in" style={n(order)}>
      <b>{cw.brand.edition}</b>
      <span>{BRAND.version}</span>
      <small>{cw.brand.fork}</small>
    </footer>
  )
}
