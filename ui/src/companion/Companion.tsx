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
 * Companion 主外殼（第 7 批收尾，獨立重寫）。
 * 首次執行走 Onboarding，其後教學（Lesson／Tour／Launch），
 * 最後進入分區房間：左欄導覽、中間頁面、右側平板預覽。
 * 分區、階段、姿勢、光暈、轉場時序與原版逐項一致；
 * 開啟邏輯不在此處，未作任何改動。
 * 文案沿用語言系統 43 種語言；載入與主機無回應訊息
 * 沿用原有中文提示，不新增文案鍵。
 */

const SECTION_GROUPS: SectionId[][] = [
  ['screen', 'controls', 'customize'],
  ['accounts', 'map'],
  ['setup', 'about'],
  ['support'],
]
const TOUR_ORDER = SECTION_GROUPS.flat()

const SECTION_PAGES: Record<SectionId, ComponentType<PageProps>> = {
  screen: ScreenPage,
  controls: Controls,
  customize: Customize,
  accounts: Accounts,
  map: MapPage,
  setup: Setup,
  about: About,
  support: Support,
}

const SECTION_GLOW: Record<SectionId, string> = {
  screen: GLOW.home,
  controls: GLOW.home,
  customize: GLOW.home,
  accounts: GLOW.youtube,
  map: GLOW.maps,
  setup: GLOW.scan,
  about: GLOW.dashboard,
  support: GLOW.home,
}

type Phase = 'lesson' | 'tour' | 'launch' | 'room'
const PHASE_POSE: Record<Phase, Pose> = { lesson: 'full', tour: 'aside', launch: 'final', room: 'aside' }

const SETUP_TIMEOUT_MS = 15_000
const PAGE_LEAVE_MS = 220
const DIVE_SETTLE_MS = 1300
const POSE_FALLBACK_MS = 150
const GO_DEDUPE_MS = 500
const REBOOT_GAP_MS = 450

export function Companion() {
  const status = useHostStatus()
  const settings = useSettings()
  const [setup, setSetup] = useState<SetupState | null>(null)
  const [setupError, setSetupError] = useState<string | null>(null)
  const [setupAttempt, setSetupAttempt] = useState(0)
  const [tutorial, setTutorial] = useState<'lesson' | 'launch' | null>(PREVIEW_TUTORIAL)
  const [gameStopped, closeGameStopped] = useGameStopped(status)

  useEffect(() => {
    let alive = true
    const timeout = new Promise<never>((_, reject) =>
      window.setTimeout(() => reject(new Error('YestPlay 主機無回應，請重試')), SETUP_TIMEOUT_MS),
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
  }, [setupAttempt])

  useShowWhenReady(setup !== null || setupError !== null)

  if (!setup) {
    return (
      <WindowChrome>
        <div className="cp-blank">
          {setupError ? (
            <div className="cp-shell-load-error">
              <p>{setupError}</p>
              <button
                type="button"
                className="cp-shell-retry"
                onClick={() => {
                  setSetupError(null)
                  setSetupAttempt((attempt) => attempt + 1)
                }}
              >
                重試
              </button>
            </div>
          ) : (
            'YestPlay 載入中…'
          )}
        </div>
      </WindowChrome>
    )
  }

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
      <Room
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

/** 視窗先隱藏，首屏繪製後才顯示，避免空白閃爍。 */
function useShowWhenReady(ready: boolean) {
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

/** 平板由潛入姿勢回到階段姿勢；視窗未繪製時以計時器保底。 */
function useArrivedPose(): boolean {
  const [arrived, setArrived] = useState(false)
  useEffect(() => {
    const frame = requestAnimationFrame(() => setArrived(true))
    const timer = window.setTimeout(() => setArrived(true), POSE_FALLBACK_MS)
    return () => {
      cancelAnimationFrame(frame)
      window.clearTimeout(timer)
    }
  }, [])
  return arrived
}

/** 指標傾斜：合併至每幀一次、量化後才寫入 CSS 變數，減輕 WebView2 壓力。 */
function useTilt(root: RefObject<HTMLDivElement | null>) {
  const frame = useRef<number | null>(null)
  const lastValue = useRef('')
  useEffect(
    () => () => {
      if (frame.current !== null) cancelAnimationFrame(frame.current)
    },
    [],
  )
  return (event: ReactPointerEvent) => {
    if (frame.current !== null) return
    const { clientX, clientY } = event
    frame.current = requestAnimationFrame(() => {
      frame.current = null
      const box = root.current?.getBoundingClientRect()
      if (!box) return
      const quantize = (value: number) => Math.round(value * 20) / 20
      const x = quantize(((clientX - box.left) / box.width) * 2 - 1)
      const y = quantize(((clientY - box.top) / box.height) * 2 - 1)
      const value = `${x},${y}`
      if (value === lastValue.current) return
      lastValue.current = value
      root.current?.style.setProperty('--tilt-x', x.toFixed(2))
      root.current?.style.setProperty('--tilt-y', y.toFixed(2))
    })
  }
}

function Room({
  setup,
  refreshSetup,
  status,
  settings,
  tutorial = null,
  tutorialDone,
  over,
}: {
  setup: SetupState
  refreshSetup: () => void
  status: HostStatus | null
  settings: SettingsState
  tutorial?: 'lesson' | 'launch' | null
  tutorialDone?: () => void
  over?: ReactNode
}) {
  const code = chosenLanguage(settings.settings?.language, setup.language)
  const words = wordsFor(code)
  const cw = companionWords(code)
  const [section, setSection] = useState<SectionId>('screen')
  const [leaving, setLeaving] = useState(false)
  const [phase, setPhase] = useState<Phase>(tutorial ?? 'room')
  const arrivedPose = useArrivedPose()
  const pose: Pose = arrivedPose ? PHASE_POSE[phase] : 'dive'
  const interactionKey = settings.settings?.interaction.key ?? DEFAULT_KEY
  const held = useHeldKey(interactionKey, settings.settings?.interaction.mode ?? 'hold', phase === 'lesson')
  const demo = useDemo()
  const [powered, setPowered] = useState(false)
  const [banner, setBanner] = useState<Banner | null>(null)
  const [scanning, setScanning] = useState(false)
  const [glow, setGlow] = useState(GLOW.home)
  const [cursor, setCursor] = useState<{ x: number; y: number; pressing: boolean } | null>(null)
  const [checks, setChecks] = useState<Record<string, GameCheck>>({})
  const checked = useCallback((dir: string, check: GameCheck) => setChecks((known) => ({ ...known, [dir]: check })), [])
  const signedIn = useSignedIn(status)
  useAskOnce()
  const [uninstalling, setUninstalling] = useState(false)
  const [choosingLanguage, setChoosingLanguage] = useState(false)
  const [leavingPc, setLeavingPc] = useState(false)
  const { custom, refresh: refreshCustom } = useCustomizations()
  const root = useRef<HTMLDivElement>(null)
  const tilt = useTilt(root)
  const diveEndsAt = useRef(performance.now() + DIVE_SETTLE_MS)
  const mapProgress = useMapProgress(status)
  const { send } = demo

  const look = settings.settings?.look
  useEffect(() => {
    if (!demo.ready || !custom) return
    send({
      type: 'looks',
      custom,
      base: FILES_BASE,
      wallpaper: look?.wallpaper ?? null,
      iconSet: look?.iconSet ?? null,
      iconStyle: look?.iconStyle ?? 'auto',
    })
  }, [demo.ready, custom, look?.wallpaper, look?.iconSet, look?.iconStyle, send])

  const lastGo = useRef<{ route: string; at: number } | null>(null)
  const screen: Screen = {
    send,
    go: (route) => {
      const now = performance.now()
      if (lastGo.current?.route === route && now - lastGo.current.at < GO_DEDUPE_MS) return
      lastGo.current = { route, at: now }
      send({ type: 'go', to: route })
    },
    locate: demo.locate,
    ready: demo.ready,
    banner: setBanner,
    scan: setScanning,
    glow: setGlow,
    cursor: setCursor,
    reboot: () => {
      send({ type: 'power', on: false })
      window.setTimeout(() => send({ type: 'power', on: true }), REBOOT_GAP_MS)
    },
    powered,
    leaving,
    settling: () => Math.max(0, diveEndsAt.current - performance.now()),
  }

  useEffect(() => {
    if (!demo.ready || powered) return
    send({ type: 'power', on: true })
    setPowered(true)
  }, [demo.ready, powered, send])

  useEffect(() => {
    if (demo.ready) send({ type: 'language', code })
  }, [demo.ready, code, send])

  const map = defaultMapAddress(status)
  const mapKey = map ? `${map.base}#${map.built}` : ''
  useEffect(() => {
    if (map) send({ type: 'map', base: map.base, built: map.built })
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [mapKey, demo.ready, send])

  const open = (next: SectionId) => {
    if (next === section || leaving) return
    setLeaving(true)
    window.setTimeout(() => {
      setSection(next)
      setLeaving(false)
    }, PAGE_LEAVE_MS)
  }

  const nextInTour = () => {
    const at = TOUR_ORDER.indexOf(section)
    if (at === TOUR_ORDER.length - 1) setPhase('launch')
    else open(TOUR_ORDER[at + 1])
  }

  const roomShown = phase === 'tour' || phase === 'room'
  const page: PageProps = {
    status,
    settings,
    setup,
    refreshSetup,
    cw,
    checks,
    mapProgress,
    checked,
    signedIn,
    uninstall: () => setUninstalling(true),
    chooseLanguage: () => setChoosingLanguage(true),
    custom,
    refreshCustom,
    tutorial: () => setPhase('lesson'),
  }
  const SectionPage = SECTION_PAGES[section]

  return (
    <div
      ref={root}
      className="ob cp"
      lang={words.locale}
      data-power={powered || undefined}
      data-leaving-pc={leavingPc || undefined}
      data-phase={phase}
      style={{ '--section-glow': SECTION_GLOW[section] } as CSSProperties}
      onPointerMove={tilt}
    >
      {settings.error && phase === 'room' && (
        <div className="cp-shell-settings-error" role="alert">
          {settings.error}
        </div>
      )}
      <TruckScreen frame={demo.frame} ready={demo.ready} pose={pose} glow={glow} banner={banner} scanning={scanning}>
        <GlassCursor
          x={cursor?.x ?? 640}
          y={cursor?.y ?? 420}
          pressing={cursor?.pressing ?? false}
          visible={cursor !== null}
        />
        {phase === 'lesson' && <TouchLayer active={held} press={(at) => send({ type: 'press', ...at })} />}
      </TruckScreen>
      <WordsContext.Provider value={{ words, code }}>
        <RoomText.Provider value={{ locale: words.locale, back: words.back }}>
          <ScreenContext.Provider value={screen}>
            {phase === 'lesson' && (
              <Lesson
                cw={cw}
                interactionKey={interactionKey}
                held={held}
                route={demo.route}
                next={() => {
                  open('screen')
                  setPhase('tour')
                }}
              />
            )}
            {phase === 'launch' && (
              <Launch
                done={() => {
                  setPhase('room')
                  tutorialDone?.()
                }}
              />
            )}
            {roomShown && (
              <SectionList
                section={section}
                open={open}
                cw={cw}
                words={words}
                status={status}
                signedIn={signedIn}
                settings={settings}
                setup={setup}
                mapProgress={mapProgress}
              />
            )}
            {roomShown && (
              <PageBoundary
                key={section}
                title={cw.pageFailed.title}
                text={cw.pageFailed.text}
                retry={cw.pageFailed.retry}
              >
                <SectionPage {...page} />
              </PageBoundary>
            )}
            {phase === 'tour' && (
              <TourCard
                cw={cw}
                section={section}
                last={section === TOUR_ORDER[TOUR_ORDER.length - 1]}
                next={nextInTour}
              />
            )}
            {choosingLanguage && (
              <LanguageSheet
                cw={cw}
                settings={settings}
                game={chosenLanguage(null, setup.language)}
                close={() => setChoosingLanguage(false)}
              />
            )}
            {uninstalling && (
              <UninstallSheet cw={cw} close={() => setUninstalling(false)} farewell={() => setLeavingPc(true)} />
            )}
            {phase === 'room' && <FinishUpdate cw={cw} setup={setup} />}
            {over}
          </ScreenContext.Provider>
        </RoomText.Provider>
      </WordsContext.Provider>
    </div>
  )
}

function sidebarValues({
  cw,
  words,
  status,
  signedIn,
  keyName,
  setup,
  mapProgress,
  version,
}: {
  cw: ResolvedCompanionWords
  words: Words
  status: HostStatus | null
  signedIn: SignedIn
  keyName: string
  setup: SetupState
  mapProgress: MapProgress
  version: string
}): Record<SectionId, string> {
  const state = screenState(status)
  const accounts =
    signedIn.youtube === null && signedIn.spotify === null && signedIn.appleMusic === null
      ? ''
      : [signedIn.youtube && 'YouTube', signedIn.spotify && 'Spotify', signedIn.appleMusic && 'Apple Music']
          .filter(Boolean)
          .join(', ') || cw.values.none
  return {
    screen:
      state === 'live'
        ? cw.values.on
        : state === 'original'
          ? cw.values.off
          : state === 'notInCab'
            ? cw.values.waiting
            : state === 'unsupported'
              ? cw.screen.screenUnsupported
              : '',
    controls: keyName,
    customize: '',
    accounts,
    map: mapValue(status, mapProgress, cw, words),
    setup: GAME_KINDS.filter((kind) => setup.games.some((game) => game.kind === kind))
      .map((kind) => GAME_SHORT_NAMES[kind])
      .join(' & '),
    about: version,
    support: '',
  }
}

function mapValue(status: HostStatus | null, progress: MapProgress, cw: ResolvedCompanionWords, words: Words): string {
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

function useVersion(): string {
  const [version, setVersion] = useState('')
  useEffect(() => {
    appVersion().then(setVersion, () => setVersion(BRAND.version))
  }, [])
  return version
}

function SectionList({
  section,
  open,
  cw,
  words,
  status,
  signedIn,
  settings,
  setup,
  mapProgress,
}: {
  section: SectionId
  open(section: SectionId): void
  cw: ResolvedCompanionWords
  words: Words
  status: HostStatus | null
  signedIn: SignedIn
  settings: SettingsState
  setup: SetupState
  mapProgress: MapProgress
}) {
  const list = useRef<HTMLElement>(null)
  const [lit, setLit] = useState<{ top: number; height: number } | null>(null)
  const version = useVersion()
  const state = screenState(status)
  const host = useHostFreshness()
  const keyName = useKeyName(settings.settings?.interaction.key ?? DEFAULT_KEY, words)

  useLayoutEffect(() => {
    const row = list.current?.querySelector<HTMLElement>(`[data-section="${section}"]`)
    if (row) setLit({ top: row.offsetTop, height: row.offsetHeight })
  }, [section])

  const value = sidebarValues({ cw, words, status, signedIn, keyName, setup, mapProgress, version })
  let place = 2

  return (
    <nav ref={list} className="cp-list" aria-label={BRAND.name}>
      <header className="cp-brand ob-in" style={n(0)}>
        <img src={BRAND.logo} alt="" />
        <span>
          <b>{BRAND.name}</b>
          <span className="cp-tagline">{cw.brand.tagline}</span>
          <span className="cp-state" data-state={state}>
            <i />
            {host.freshness === 'stale'
              ? `主機無回應${host.ageSeconds ? ` ${host.ageSeconds}s` : ''}`
              : cw.state[state]}
          </span>
        </span>
      </header>
      {lit && <i className="cp-lit" style={{ top: lit.top, height: lit.height }} />}
      {SECTION_GROUPS.map((group, groupIndex) => (
        <div key={groupIndex} className="cp-group">
          {group.map((id) => (
            <button
              key={id}
              type="button"
              className="cp-row ob-in"
              style={n(place++)}
              data-section={id}
              data-here={id === section || undefined}
              onClick={() => open(id)}
            >
              <b>{cw.sections[id]}</b>
              <span>{value[id]}</span>
            </button>
          ))}
        </div>
      ))}
      <footer className="cp-fork ob-in" style={n(place++)}>
        <b>{cw.brand.edition}</b>
        <span>{BRAND.version}</span>
        <small>{cw.brand.fork}</small>
      </footer>
    </nav>
  )
}
