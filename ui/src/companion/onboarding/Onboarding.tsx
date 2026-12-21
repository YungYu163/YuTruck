import { type CSSProperties, type PointerEvent, type ReactNode, useContext, useEffect, useRef, useState } from 'react'
import { hvtMapMessage } from '../../cabin/maps/blockedMap'
import {
  checkGame,
  chooseGameFolder,
  defaultMapAddress,
  GAME_KINDS,
  GAME_NAMES,
  installIntoGame,
  type GameCheck,
  type GameInfo,
  type InstallReport,
  type ProfileCheck,
  type SetupState,
} from '../setup'
import {
  appleMusicCheck,
  appleMusicSignIn,
  appleMusicSignOut,
  spotifyCheck,
  spotifySignIn,
  spotifySignOut,
  youtubeCheck,
  youtubeSignIn,
  youtubeSignOut,
  type HostStatus,
  type MapStage,
} from '../useHostStatus'
import { DEFAULT_KEY, KEY_PRESETS, type KeyCode, type KeyPreset, type SettingsState } from '../useSettings'
import { memoryNote } from '../pages/page'
import { companionWords } from '../pages/words'
import '../room/room.css'
import { GlassCursor, TruckScreen, type Banner, type Pose } from '../room/TruckScreen'
import {
  banner,
  explain,
  gameSummary,
  MAP_STAGES,
  RoomText,
  useChecking,
  useGameRunning,
  useGlidingProgress,
  useSignOut,
  useWords,
  WordsContext,
} from '../room/room'
import {
  GLOW,
  ON_SCREEN,
  openAndClose,
  ScreenContext,
  useScreen,
  useScreenAt,
  useTour,
  type Screen,
} from '../room/screen'
import { useDemo } from '../room/useDemo'
import { chosenLanguage, count, fill, list, percent, wordsFor, type Words } from './words'
import './Onboarding.css'

/* YestPlay 首次設定（companion 第 6 批大件第一段）：十一步由歡迎、選遊戲、檢查、
   速度、安裝、地圖、操作、帳戶到教學銜接。步驟元件為本頁自家實現，不再借用
   room parts；平板（TruckScreen）、示範指令與開啟邏輯原封不動。文案全用語言
   系統既有鍵，43 種語言跟隨。美感前五項：琥珀只表示目前狀態（目前步點、已選
   遊戲／按鍵、進行中階段），冰青只表示可按；字體三級；按下 160ms 縮放；入場
   200ms 只用 transform/opacity；卡片統一圓角間距。 */

const STEP_FLOW = [
  { id: 'welcome', pose: 'hero' },
  { id: 'game', pose: 'side' },
  { id: 'check', pose: 'side' },
  { id: 'speed', pose: 'side' },
  { id: 'install', pose: 'side' },
  { id: 'map', pose: 'side' },
  { id: 'controls', pose: 'side' },
  { id: 'accounts', pose: 'side' },
  { id: 'spotify', pose: 'side' },
  { id: 'appleMusic', pose: 'side' },
  { id: 'tutorial', pose: 'final' },
] as const satisfies readonly { id: string; pose: Pose }[]
type StepId = (typeof STEP_FLOW)[number]['id']
const poseOf = (id: StepId): Pose => STEP_FLOW.find((step) => step.id === id)?.pose ?? 'side'

/** 步驟文字離開到下一步文字到來之間的間隔。 */
const LEAVE_MS = 240
/** 平板開機動畫由亮起至主畫面的時間，歡迎步等它播完才出字。 */
const BOOT_MS = 2900
/** 平板移往新位置所需時間（room.css `.ts` transform）。 */
const POSE_MS = 1300
/** 平板內容在移動結束前這麼久先換好，尾段幾乎不動。 */
const POSE_OVERLAP_MS = 250
/** 完成時潛入平板的時間，之後交棒教學。 */
const DIVE_MS = 1100

export function Onboarding({
  initial,
  status,
  settings,
  onFinished,
  mapAddress = defaultMapAddress,
  over,
}: {
  initial: SetupState
  status: HostStatus | null
  settings: SettingsState
  /** 首次設定完成：接教學起點，或跳至教學結尾。 */
  onFinished(start: 'lesson' | 'launch'): void
  mapAddress?: (status: HostStatus | null) => { base: string; built: number | null } | null
  /** 蓋在一切之上的彈窗（GameStoppedSheet）。 */
  over?: ReactNode
}) {
  const [step, setStep] = useState<StepId>('welcome')
  const [leaving, setLeaving] = useState(false)
  const [finishing, setFinishing] = useState(false)
  // 要安裝的每款遊戲（每款一個安裝位置）、其檢查結果與安裝報告，跨步保留，
  // 直至玩家改選該遊戲的另一個安裝位置。
  const [games, setGames] = useState<GameInfo[]>(() => firstChoice(initial))
  const [checks, setChecks] = useState<Record<string, GameCheck>>({})
  const [installed, setInstalled] = useState<Record<string, InstallReport>>({})
  const demo = useDemo()
  const [powered, setPowered] = useState(false)
  const [bannerShown, setBannerShown] = useState<Banner | null>(null)
  const [scanning, setScanning] = useState(false)
  const [glow, setGlow] = useState(GLOW.boot)
  const [cursor, setCursor] = useState<{ x: number; y: number; pressing: boolean } | null>(null)
  const root = useRef<HTMLDivElement>(null)
  const index = STEP_FLOW.findIndex((each) => each.id === step)
  // 語言跟隨已選設定，否則遊戲語言，再否則 Windows（遊戲未啟動過）。
  const code = chosenLanguage(settings.settings?.language, initial.language)
  const words = wordsFor(code)

  // 平板移動結束時刻：內容在移動後才換，免得應用啟動拖慢移動造成跳格。
  const moveEnds = useRef(0)
  const go = (to: number) => {
    if (leaving || to < 0 || to >= STEP_FLOW.length) return
    if (STEP_FLOW[to].pose !== poseOf(step)) moveEnds.current = performance.now() + LEAVE_MS + POSE_MS
    setLeaving(true)
    window.setTimeout(() => {
      setStep(STEP_FLOW[to].id)
      setLeaving(false)
    }, LEAVE_MS)
  }
  const next = () => go(index + 1)
  const back = index > 1 ? () => go(index - 1) : undefined

  const { send } = demo
  // 同一路由短時間內重送要丟棄：開發時 effect 跑兩次，平板會把第二次當玩家
  // 按壓而即時完成動畫，應用便未開先現。
  const lastGo = useRef<{ route: string; at: number } | null>(null)
  const screen: Screen = {
    send,
    go: (route) => {
      const now = performance.now()
      if (lastGo.current?.route === route && now - lastGo.current.at < 500) return
      lastGo.current = { route, at: now }
      send({ type: 'go', to: route })
    },
    locate: demo.locate,
    ready: demo.ready,
    banner: setBannerShown,
    scan: setScanning,
    glow: setGlow,
    cursor: setCursor,
    reboot: () => {
      send({ type: 'power', on: false })
      window.setTimeout(() => send({ type: 'power', on: true }), 450)
    },
    powered,
    leaving,
    settling: () => Math.max(0, moveEnds.current - POSE_OVERLAP_MS - performance.now()),
  }

  // 示範頁就緒後平板才亮起：開機動畫，然後主畫面。
  useEffect(() => {
    if (!demo.ready || powered) return
    const timer = window.setTimeout(() => {
      send({ type: 'power', on: true })
      setPowered(true)
    }, 700)
    return () => window.clearTimeout(timer)
  }, [demo.ready, powered, send])

  // 平板內介面與首次設定說同一種語言。
  useEffect(() => {
    if (demo.ready) send({ type: 'language', code })
  }, [demo.ready, code, send])

  // 地圖一有成品便送上平板顯示。
  const map = mapAddress(status)
  const mapKey = map ? `${map.base}#${map.built}` : ''
  useEffect(() => {
    if (map) send({ type: 'map', base: map.base, built: map.built })
    // 以地圖地址與建置編號為鍵。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [mapKey, demo.ready, send])

  // 滑鼠令平板微微轉向。
  const tilt = (event: PointerEvent) => {
    const box = root.current?.getBoundingClientRect()
    if (!box) return
    root.current?.style.setProperty('--tilt-x', (((event.clientX - box.left) / box.width) * 2 - 1).toFixed(3))
    root.current?.style.setProperty('--tilt-y', (((event.clientY - box.top) / box.height) * 2 - 1).toFixed(3))
  }

  const finish = (start: 'lesson' | 'launch') => {
    setFinishing(true)
    window.setTimeout(() => onFinished(start), DIVE_MS)
  }

  const chooseGame = (chosen: GameInfo) =>
    // 取代同款遊戲先前選的位置，另一款保留。
    setGames(
      GAME_KINDS.flatMap((kind) => (kind === chosen.kind ? chosen : (games.find((game) => game.kind === kind) ?? []))),
    )

  return (
    <div
      ref={root}
      className="ob cp-onboarding"
      lang={words.locale}
      data-power={powered || undefined}
      data-finishing={finishing || undefined}
      onPointerMove={tilt}
    >
      <TruckScreen
        frame={demo.frame}
        ready={demo.ready}
        pose={finishing ? 'dive' : poseOf(step)}
        glow={glow}
        banner={bannerShown}
        scanning={scanning}
      >
        <GlassCursor
          x={cursor?.x ?? 640}
          y={cursor?.y ?? 420}
          pressing={cursor?.pressing ?? false}
          visible={cursor !== null}
        />
      </TruckScreen>
      <WordsContext.Provider value={{ words, code }}>
        <RoomText.Provider value={{ locale: words.locale, back: words.back }}>
          <ScreenContext.Provider value={screen}>
            {step === 'welcome' && <WelcomeStep next={next} />}
            {step === 'game' && (
              <GameStep found={initial.found} games={games} choose={chooseGame} next={next} back={back} />
            )}
            {step === 'check' && games.length > 0 && (
              <CheckStep
                games={games}
                checks={checks}
                checked={(dir, check) => setChecks((known) => ({ ...known, [dir]: check }))}
                next={next}
                back={back}
              />
            )}
            {step === 'speed' && <SpeedStep settings={settings} next={next} back={back} />}
            {step === 'install' && games.length > 0 && (
              <InstallStep
                games={games}
                reports={installed}
                reported={(dir, report) => setInstalled((known) => ({ ...known, [dir]: report }))}
                next={next}
                back={back}
              />
            )}
            {step === 'map' && <MapStep status={status} next={next} back={back} />}
            {step === 'controls' && <ControlsStep settings={settings} next={next} back={back} />}
            {step === 'accounts' && <YouTubeStep status={status} next={next} back={back} />}
            {step === 'spotify' && <ServiceStep service="spotify" status={status} next={next} back={back} />}
            {step === 'appleMusic' && <ServiceStep service="appleMusic" status={status} next={next} back={back} />}
            {step === 'tutorial' && <TutorialStep code={code} finish={finish} back={back} />}
            {over}
          </ScreenContext.Provider>
        </RoomText.Provider>
      </WordsContext.Provider>
      <div className="cp-onboarding-dots" aria-hidden>
        {STEP_FLOW.map((each, at) => (
          <i key={each.id} data-here={at === index || undefined} data-passed={at < index || undefined} />
        ))}
      </div>
    </div>
  )
}

/** 起始選擇：每款遊戲一個安裝位置，先前設定過的優先，否則找到的。 */
function firstChoice(initial: SetupState): GameInfo[] {
  return GAME_KINDS.flatMap((kind) => {
    const setUp = initial.games.find((game) => game.kind === kind)
    const found = initial.found.find((game) => game.kind === kind)
    return setUp ?? found ?? []
  })
}

function gameNames(games: GameInfo[]): string {
  return games.map((game) => GAME_NAMES[game.kind]).join(' · ')
}

function WelcomeStep({ next }: { next(): void }) {
  const screen = useScreen()
  // 平板開機動畫播完，歡迎字才出現。
  const [booted, setBooted] = useState(false)
  useEffect(() => {
    if (!screen.powered) return
    const timer = window.setTimeout(() => setBooted(true), BOOT_MS)
    return () => window.clearTimeout(timer)
  }, [screen.powered])
  const words = useWords()
  useScreenAt('home', GLOW.home, null)
  useTour(
    booted
      ? [
          { tap: ON_SCREEN.page(2), then: 3400 },
          { tap: ON_SCREEN.page(1), then: 4200 },
        ]
      : null,
    2200,
  )
  if (!booted) return null
  return (
    <StepPanel
      place="below"
      title={words.welcome.title}
      sub={words.welcome.sub}
      action={<StepButton onClick={next}>{words.welcome.start}</StepButton>}
    />
  )
}

function GameStep({
  found,
  games,
  choose,
  next,
  back,
}: {
  found: GameInfo[]
  games: GameInfo[]
  choose(game: GameInfo): void
  next(): void
  back?: () => void
}) {
  // 所有已知安裝位置：找到的，加上玩家手選的。
  const [known, setKnown] = useState(() => [
    ...found,
    ...games.filter((game) => !found.some((each) => each.dir === game.dir)),
  ])
  const [error, setError] = useState<string | null>(null)
  const running = useGameRunning()
  const words = useWords()
  const w = words.game
  useScreenAt(
    'dashboard',
    GLOW.dashboard,
    games.length
      ? games.length > 1
        ? { title: gameNames(games), detail: games.map((game) => game.version ?? '').join(' · ') }
        : { title: gameNames(games), detail: gameSummary(words, games[0]) }
      : { title: w.titleMissing, detail: w.bannerMissing },
  )

  const pick = async () => {
    try {
      const chosen = await chooseGameFolder(w.picker)
      if (!chosen) return
      setError(null)
      if (!known.some((each) => each.dir === chosen.dir)) setKnown([...known, chosen])
      choose(chosen)
    } catch (e) {
      setError(explain(words, e))
    }
  }

  const byGame = GAME_KINDS.map((kind) => known.filter((game) => game.kind === kind)).filter((each) => each.length)
  const sub = !known.length
    ? w.missing
    : byGame.some((installs) => installs.length > 1)
      ? w.foundMany
      : byGame.length > 1
        ? w.foundBoth
        : w.found
  return (
    <StepPanel
      place="side"
      title={!known.length ? w.titleMissing : byGame.length > 1 ? w.titleBoth : w.title}
      sub={sub}
      back={back}
      action={
        <StepButton onClick={next} disabled={!games.length || running !== false}>
          {words.continue}
        </StepButton>
      }
    >
      {byGame.map((installs, at) => (
        <CardGroup key={installs[0].kind} title={GAME_NAMES[installs[0].kind]} place={3 + at}>
          {installs.map((install) => (
            <StepRow
              key={install.dir}
              title={install.dir.replace(/[\\/]steamapps[\\/]common[\\/][^\\/]+[\\/]?$/i, '')}
              detail={gameSummary(words, install)}
              live={games.some((game) => game.dir === install.dir)}
              accessory={games.some((game) => game.dir === install.dir) ? <TickMark key={install.dir} /> : undefined}
              onClick={() => choose(install)}
            />
          ))}
        </CardGroup>
      ))}
      <CardGroup place={3 + byGame.length}>
        <StepRow title={known.length ? w.chooseAnother : w.chooseFolder} link onClick={pick} />
      </CardGroup>
      {error && <StepNote tone="bad">{error}</StepNote>}
      {running && (
        <StepNote>
          <b>{w.closeToGoOn.title}</b> {w.closeToGoOn.text}
        </StepNote>
      )}
    </StepPanel>
  )
}

function CheckStep({
  games,
  checks,
  checked,
  next,
  back,
}: {
  games: GameInfo[]
  checks: Record<string, GameCheck>
  checked(dir: string, check: GameCheck): void
  next(): void
  back?: () => void
}) {
  const screen = useScreen()
  const words = useWords()
  const w = words.check
  const [error, setError] = useState<string | null>(null)
  const done = games.every((game) => checks[game.dir])
  const key = games.map((game) => game.dir).join('|')
  useEffect(() => {
    if (done) return
    let active = true
    // 至少讓掃描動畫完整走一遍。
    const shown = new Promise((resolve) => window.setTimeout(resolve, 2200))
    const each = games
      .filter((game) => !checks[game.dir])
      .map((game) => checkGame(game.dir).then((result) => [game.dir, result] as const))
    Promise.all([Promise.all(each), shown])
      .then(([results]) => active && results.forEach(([dir, result]) => checked(dir, result)))
      .catch((e: unknown) => active && setError(explain(words, e)))
    return () => {
      active = false
    }
    // 只在所選遊戲改變時重新檢查。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, done, words])
  useEffect(() => {
    screen.scan(!done && !error)
    return () => screen.scan(false)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [done, error])
  const all = games.map((game) => checks[game.dir]).filter((check): check is GameCheck => !!check)
  const problem = all.some((check) => check.modProblem)
  const profiles = all.reduce((sum, check) => sum + check.profiles.length, 0)
  const dlcs = all.reduce((sum, check) => sum + check.dlcs, 0)
  useScreenAt(
    'home',
    done ? GLOW.home : GLOW.scan,
    done
      ? {
          title: problem ? w.notYet : w.checked,
          detail: `${count(words, w.profileCount, profiles)} · ${count(words, words.summary.dlcs, dlcs)}`,
        }
      : { title: w.checking, busy: true },
  )

  if (!done) {
    return (
      <StepPanel
        place="side"
        title={w.looking}
        sub={w.lookingSub}
        back={back}
        action={
          <StepButton onClick={next} busy={!error}>
            {words.continue}
          </StepButton>
        }
      >
        {error && <StepNote tone="bad">{error}</StepNote>}
      </StepPanel>
    )
  }

  return (
    <StepPanel
      place="side"
      title={problem ? w.titleNotYet : w.title}
      back={back}
      action={
        <StepButton onClick={next} disabled={problem}>
          {words.continue}
        </StepButton>
      }
    >
      {all.map((check, at) => (
        <GameChecked key={check.game.dir} check={check} titled={all.length > 1} place={2 + at * 4} />
      ))}
      <p className="cp-onboarding-footnote" style={rise(2 + all.length * 4)}>
        {w.mapNote}
      </p>
    </StepPanel>
  )
}

/** 一款遊戲的檢查結果：版本與 DLC、貨車、玩家檔案。 */
function GameChecked({ check, titled, place }: { check: GameCheck; titled: boolean; place: number }) {
  const words = useWords()
  const w = words.check
  const number = (value: number) => new Intl.NumberFormat(words.locale).format(value)
  return (
    <>
      {check.modProblem && (
        <StepNote tone="bad">
          <b>{w.cantInstall}</b> {check.modProblem}
        </StepNote>
      )}
      {check.otherApps.includes('ymnOne') && (
        <StepNote tone="bad">
          <b>{w.otherCarPlay.title}</b> {w.otherCarPlay.text}
        </StepNote>
      )}
      <CardGroup title={titled ? GAME_NAMES[check.game.kind] : undefined} place={place}>
        <StepRow
          title={w.version}
          value={check.game.version ?? w.unknown}
          accessory={check.game.tested ? <TickMark done /> : <StateDot tone="idle" />}
        />
        <StepRow title={w.dlcs} value={number(check.dlcs)} />
        <StepRow
          title={w.mapDlcs}
          detail={check.mapDlcs.length ? list(words, check.mapDlcs) : w.noMapDlcs}
          value={number(check.mapDlcs.length)}
        />
      </CardGroup>
      {!check.game.tested && !check.modProblem && <StepNote>{w.untested}</StepNote>}
      <CardGroup title={w.trucks} place={place + 1}>
        {check.trucks.map((truck) => (
          <StepRow
            key={truck.id}
            title={
              truck.id === 'scania-7'
                ? w.scania7
                : truck.id === 'scania-smart-dash'
                  ? w.scaniaSmartDash
                  : truck.id === 'any-truck-tablet'
                    ? w.anyTruckTablet
                    : truck.name
            }
            detail={
              truck.fit === 'ready'
                ? undefined
                : truck.fit === 'notYet'
                  ? w.truckNotYet
                  : truck.fromMod
                    ? w.notInMods
                    : w.notInGame
            }
            accessory={truck.fit === 'ready' ? <TickMark done /> : <CrossMark />}
          />
        ))}
      </CardGroup>
      <p className="cp-onboarding-footnote" style={rise(place + 2)}>
        {w.otherTrucks}
      </p>
      <CardGroup title={w.profiles} place={place + 3}>
        {check.profiles.length ? (
          check.profiles.map((profile) => <ProfileLine key={profile.dir} profile={profile} />)
        ) : (
          <StepRow title={w.noProfiles} detail={w.noProfilesDetail} />
        )}
      </CardGroup>
    </>
  )
}

/** 玩家檔案一行：所玩地圖與地圖 MOD，讀不到的 MOD 數目附在後面。 */
function ProfileLine({ profile }: { profile: ProfileCheck }) {
  const { words, code } = useContext(WordsContext)
  const w = words.check
  if (profile.hvtMap) {
    return <StepRow title={profile.name} detail={hvtMapMessage(code)} accessory={<CrossMark />} />
  }
  const map = profile.map === 'europe' || profile.map === 'usa' ? w.baseMap : profile.map
  const withMods = profile.mapMods.length ? fill(w.withMods, { map, mods: list(words, profile.mapMods) }) : map
  const unreadable = profile.unreadable > 0 ? ` (${count(words, w.unreadable, profile.unreadable)})` : ''
  return <StepRow title={profile.name} detail={`${withMods}${unreadable}`} accessory={<TickMark done />} />
}

function InstallStep({
  games,
  reports,
  reported,
  next,
  back,
}: {
  games: GameInfo[]
  reports: Record<string, InstallReport>
  reported(dir: string, report: InstallReport): void
  next(): void
  back?: () => void
}) {
  const screen = useScreen()
  const words = useWords()
  const w = words.install
  const [installing, setInstalling] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const done = games.every((game) => reports[game.dir]?.done)
  // 回到已完成的安裝步便直接算完成，不再重播平板開機。
  const [celebrated, setCelebrated] = useState(done)
  const running = useGameRunning()

  // 逐款安裝未完成的，一款未能完成即停下，說明原因。
  const install = async (administrator: boolean) => {
    setInstalling(true)
    setError(null)
    try {
      let all = true
      for (const game of games) {
        if (reports[game.dir]?.done) continue
        const result = await installIntoGame(game.dir, administrator)
        reported(game.dir, result)
        if (!result.done) {
          all = false
          break
        }
      }
      if (all) {
        // 插件已入遊戲：平板重新開機一次。
        screen.reboot()
        window.setTimeout(() => setCelebrated(true), BOOT_MS + 450)
      }
    } catch (e) {
      setError(explain(words, e))
    } finally {
      setInstalling(false)
    }
  }

  const waiting = games.map((game) => reports[game.dir]).find((report) => report && !report.done) ?? null
  const plugin = waiting?.plugin
  useScreenAt(
    'home',
    done ? GLOW.boot : GLOW.home,
    installing
      ? banner({ ...w.banners.installing, text: w.plugin }, true)
      : done
        ? celebrated
          ? banner(w.banners.done)
          : null
        : plugin?.state === 'needsAdministrator' || plugin?.state === 'declined'
          ? banner(w.banners.permission)
          : plugin?.state === 'inUse'
            ? banner(w.banners.inUse)
            : waiting
              ? banner(w.banners.failed)
              : banner({ ...w.banners.ready, text: w.pluginDetail }),
  )

  const toneOf = (report: InstallReport | undefined) =>
    installing && !report?.done
      ? 'busy'
      : report?.plugin.state === 'installed'
        ? 'good'
        : report?.plugin.state === 'failed'
          ? 'bad'
          : 'idle'
  const asAdministrator = plugin?.state === 'needsAdministrator' || plugin?.state === 'declined'

  return (
    <StepPanel
      place="side"
      title={done ? w.titleDone : w.title}
      sub={w.sub}
      // 平板重開期間玩家要等它：下一步會在平板開啟應用。
      back={installing || (done && !celebrated) ? undefined : back}
      action={
        done ? (
          <StepButton onClick={next} busy={!celebrated}>
            {words.continue}
          </StepButton>
        ) : (
          <StepButton onClick={() => install(asAdministrator)} busy={installing} disabled={running !== false}>
            {asAdministrator ? w.asAdministrator : waiting || error ? w.tryAgain : w.install}
          </StepButton>
        )
      }
    >
      <CardGroup place={4}>
        {games.map((game) => {
          const tone = toneOf(reports[game.dir])
          return (
            <StepRow
              key={game.dir}
              title={games.length > 1 ? GAME_NAMES[game.kind] : w.plugin}
              detail={w.pluginDetail}
              live={tone === 'good'}
              accessory={tone === 'good' ? <TickMark done /> : <StateDot tone={tone} />}
            />
          )
        })}
      </CardGroup>
      {running && !done && (
        <StepNote>
          <b>{w.closeToInstall.title}</b> {w.closeToInstall.text}
        </StepNote>
      )}
      {plugin?.state === 'inUse' && (
        <StepNote>
          <b>{w.inUse.title}</b> {w.inUse.text}
        </StepNote>
      )}
      {plugin?.state === 'needsAdministrator' && (
        <StepNote tone="calm">
          <b>{w.needsAdministrator.title}</b> {w.needsAdministrator.text}
        </StepNote>
      )}
      {plugin?.state === 'declined' && (
        <StepNote>
          <b>{w.declined.title}</b> {w.declined.text}
        </StepNote>
      )}
      {plugin?.state === 'failed' && (
        <StepNote tone="bad">
          <b>{w.pluginFailed}</b> {explain(words, plugin.error)}
        </StepNote>
      )}
      {waiting?.modError && (
        <StepNote tone="bad">
          <b>{w.modFailed}</b> {explain(words, waiting.modError)}
        </StepNote>
      )}
      {error && <StepNote tone="bad">{error}</StepNote>}
    </StepPanel>
  )
}

function MapStep({ status, next, back }: { status: HostStatus | null; next(): void; back?: () => void }) {
  const map = status?.map ?? { state: 'unknown' as const }
  const building = map.state === 'building' ? map : null
  const shown = useGlidingProgress(building?.done ?? null, building?.stage ?? null)
  // 本次到訪見過製作中：就緒後階段清單保留，全部打勾。
  const [watched, setWatched] = useState(false)
  if (building && !watched) setWatched(true)
  const settled = map.state === 'ready' || map.state === 'notAllowed' || map.state === 'failed'
  const { words, code } = useContext(WordsContext)
  const w = words.map
  const [hvtTitle, hvtText] = [
    ...new Intl.Segmenter(words.locale, { granularity: 'sentence' }).segment(hvtMapMessage(code)),
  ].map((part) => part.segment.trim())
  useScreenAt(
    'maps',
    GLOW.maps,
    map.state === 'building'
      ? {
          title: w.banners.building,
          detail: `${w.stages[map.stage].now} · ${percent(words, shown)}`,
          progress: shown,
        }
      : map.state === 'ready'
        ? banner(w.banners.ready)
        : map.state === 'waitingForGame'
          ? banner(w.banners.waiting)
          : map.state === 'waitingForMemory'
            ? banner(companionWords(code).map.memory.banner)
            : map.state === 'notAllowed'
              ? { title: hvtTitle, detail: hvtText }
              : map.state === 'failed'
                ? banner(w.banners.failed)
                : { title: w.banners.getting, busy: true },
  )

  useTour(
    map.state === 'ready'
      ? [
          { tap: ON_SCREEN.zoomOut, then: 700 },
          { tap: ON_SCREEN.zoomOut, then: 700 },
          { tap: ON_SCREEN.zoomOut, then: 3200 },
          { tap: ON_SCREEN.zoomIn, then: 700 },
          { tap: ON_SCREEN.zoomIn, then: 700 },
          { tap: ON_SCREEN.zoomIn, then: 3600 },
        ]
      : null,
    1800,
  )

  return (
    <StepPanel
      place="side"
      title={map.state === 'ready' ? w.titleReady : w.title}
      sub={w.sub}
      back={back}
      action={
        <StepButton onClick={next} disabled={!settled}>
          {words.continue}
        </StepButton>
      }
    >
      {(building || (watched && map.state === 'ready')) && (
        <BuildProgress shown={shown} stage={building?.stage ?? null} finished={map.state === 'ready'} />
      )}
      {map.state === 'failed' && <StepNote tone="bad">{map.error}</StepNote>}
      {map.state === 'waitingForGame' && (
        <StepNote>
          <b>{w.waiting.title}</b> {w.waiting.text}
        </StepNote>
      )}
      {map.state === 'waitingForMemory' && (
        <StepNote>
          <b>{companionWords(code).map.memory.note.title}</b>{' '}
          {memoryNote(companionWords(code), words.locale, map.needed, map.free)}
        </StepNote>
      )}
    </StepPanel>
  )
}

/** 安裝前先問地圖製作速度：快速準備預設關，玩家親手開；另要勾選已讀，
 *  繼續鍵才可用。選擇即地圖頁的快速準備設定，之後可在該頁更改。 */
function SpeedStep({ settings, next, back }: { settings: SettingsState; next(): void; back?: () => void }) {
  const current = settings.settings
  const { words, code } = useContext(WordsContext)
  const w = words.speed
  const cw = companionWords(code).map
  const [read, setRead] = useState(false)
  useScreenAt('maps', GLOW.maps, null)
  return (
    <StepPanel
      place="side"
      title={w.title}
      sub={w.sub}
      back={back}
      action={
        <StepButton onClick={next} disabled={!read || !current}>
          {words.continue}
        </StepButton>
      }
    >
      <CardGroup place={4}>
        <StepRow
          title={cw.fast}
          detail={cw.fastDetail}
          accessory={
            <Toggle
              on={current?.map.fast ?? false}
              disabled={!current}
              label={cw.fast}
              change={(fast) => current && settings.update({ ...current, map: { ...current.map, fast } })}
            />
          }
        />
      </CardGroup>
      <CardGroup place={5}>
        <StepRow title={w.confirm} wrap accessory={<TickBox on={read} label={w.confirm} change={setRead} />} />
      </CardGroup>
      {settings.error && <StepNote tone="bad">{settings.error}</StepNote>}
    </StepPanel>
  )
}

function ControlsStep({ settings, next, back }: { settings: SettingsState; next(): void; back?: () => void }) {
  const current = settings.settings
  const words = useWords()
  useScreenAt('home', GLOW.home, null)
  // 按住操作鍵逐個點開應用示範。
  useTour([
    ...openAndClose('music', GLOW.music),
    ...openAndClose('weather', GLOW.weather),
    ...openAndClose('maps', GLOW.maps),
  ])
  return (
    <StepPanel
      place="side"
      title={words.controls.title}
      sub={words.controls.sub}
      back={back}
      action={<StepButton onClick={next}>{words.continue}</StepButton>}
    >
      <KeyPicker
        value={current?.interaction.key ?? DEFAULT_KEY}
        disabled={!current}
        place={4}
        choose={(key) => current && settings.update({ ...current, interaction: { ...current.interaction, key } })}
      />
      {settings.error && <StepNote tone="bad">{settings.error}</StepNote>}
    </StepPanel>
  )
}

function YouTubeStep({ status, next, back }: { status: HostStatus | null; next(): void; back?: () => void }) {
  const signedIn = status?.youtubeSignedIn ?? false
  const signingIn = status?.youtubeSigningIn ?? false
  const checking = useChecking(status?.youtubeSignedIn != null, youtubeCheck)
  const signOut = useSignOut(signedIn, youtubeSignOut)
  const words = useWords()
  const w = words.accounts
  useScreenAt('youtube', GLOW.youtube, signingIn ? banner(w.signingIn, true) : null)
  return (
    <StepPanel
      place="side"
      title={w.title}
      sub={w.sub}
      back={back}
      action={
        <StepButton onClick={next} disabled={checking}>
          {signedIn ? words.continue : w.notNow}
        </StepButton>
      }
    >
      <CardGroup place={4}>
        <StepRow
          title="YouTube"
          detail={checking ? undefined : signingIn ? w.finishInWindow : signedIn ? w.signedIn : w.notSignedIn}
          live={signedIn}
          accessory={
            checking ? (
              <Spinner />
            ) : signedIn ? (
              <StepButton glass small busy={signOut.signingOut} onClick={signOut.start}>
                {w.signOut}
              </StepButton>
            ) : (
              <StepButton glass small busy={signingIn} onClick={() => youtubeSignIn()}>
                {w.signIn}
              </StepButton>
            )
          }
        />
      </CardGroup>
    </StepPanel>
  )
}

/** Spotify 與 Apple Music 登入步：服務自己的登入視窗在桌面開啟，平板同時
 *  顯示其應用。按鈕與狀態文案沿用帳戶步，各自標題說明用途。 */
const SERVICE_STEPS = {
  spotify: {
    name: 'Spotify',
    app: 'spotify',
    glow: GLOW.spotify,
    signedIn: (status: HostStatus | null) => status?.spotifySignedIn,
    signingIn: (status: HostStatus | null) => status?.spotifySigningIn ?? false,
    check: spotifyCheck,
    signIn: spotifySignIn,
    signOut: spotifySignOut,
  },
  appleMusic: {
    name: 'Apple Music',
    app: 'music',
    glow: GLOW.music,
    signedIn: (status: HostStatus | null) => status?.appleMusicSignedIn,
    signingIn: (status: HostStatus | null) => status?.appleMusicSigningIn ?? false,
    check: appleMusicCheck,
    signIn: appleMusicSignIn,
    signOut: appleMusicSignOut,
  },
} as const

function ServiceStep({
  service,
  status,
  next,
  back,
}: {
  service: keyof typeof SERVICE_STEPS
  status: HostStatus | null
  next(): void
  back?: () => void
}) {
  const it = SERVICE_STEPS[service]
  const signedIn = it.signedIn(status) ?? false
  const signingIn = it.signingIn(status)
  const checking = useChecking(it.signedIn(status) != null, it.check)
  const signOut = useSignOut(signedIn, it.signOut)
  const words = useWords()
  const w = words.accounts
  const s = words[service]
  useScreenAt(it.app, it.glow, signingIn ? banner(s.signingIn, true) : null)
  return (
    <StepPanel
      place="side"
      title={s.title}
      sub={s.sub}
      back={back}
      action={
        <StepButton onClick={next} disabled={checking}>
          {signedIn ? words.continue : w.notNow}
        </StepButton>
      }
    >
      <CardGroup place={4}>
        <StepRow
          title={it.name}
          detail={checking ? undefined : signingIn ? s.finishInWindow : signedIn ? w.signedIn : w.notSignedIn}
          live={signedIn}
          accessory={
            checking ? (
              <Spinner />
            ) : signedIn ? (
              <StepButton glass small busy={signOut.signingOut} onClick={signOut.start}>
                {w.signOut}
              </StepButton>
            ) : (
              <StepButton glass small busy={signingIn} onClick={() => it.signIn()}>
                {w.signIn}
              </StepButton>
            )
          }
        />
      </CardGroup>
    </StepPanel>
  )
}

/** 最後一步：開始教學潛入平板學習，或跳過至教學結尾。 */
function TutorialStep({
  code,
  finish,
  back,
}: {
  code: string
  finish(start: 'lesson' | 'launch'): void
  back?: () => void
}) {
  const w = companionWords(code).tutorial.intro
  useScreenAt('dashboard', GLOW.dashboard, null)
  useTour(
    [
      { tap: ON_SCREEN.homeButton, glow: GLOW.home, then: 3400 },
      { tap: ON_SCREEN.homeButton, glow: GLOW.dashboard, then: 4600 },
    ],
    2600,
  )
  return (
    <StepPanel
      place="below"
      title={w.title}
      sub={w.sub}
      back={back}
      action={
        <>
          <StepButton glass onClick={() => finish('launch')}>
            {w.skip}
          </StepButton>
          <StepButton onClick={() => finish('lesson')}>{w.start}</StepButton>
        </>
      }
    />
  )
}

/* ---------- 本頁自家步驟元件 ---------- */

const rise = (place: number) => ({ '--n': place }) as CSSProperties

/** 標題逐字升起：以語言的詞界分詞，標點跟隨前詞，免得行首出現標點；
 *  中日文無空格時按可斷行處分段。 */
function headlineParts(title: string, locale: string): { letters: string[]; start: number }[] {
  const graphemes = (text: string) =>
    [...new Intl.Segmenter(locale, { granularity: 'grapheme' }).segment(text)].map((part) => part.segment)
  const parts: { letters: string[]; start: number }[] = []
  let start = 0
  for (const { segment } of new Intl.Segmenter(locale, { granularity: 'word' }).segment(title)) {
    const letters = graphemes(segment)
    if (parts.length && !/\p{L}|\p{N}/u.test(segment)) {
      parts[parts.length - 1].letters.push(...letters)
    } else {
      parts.push({ letters, start })
    }
    start += letters.length
  }
  return parts
}

function StepPanel({
  place,
  title,
  sub,
  children,
  back,
  action,
}: {
  place: 'side' | 'below'
  title: string
  sub?: ReactNode
  children?: ReactNode
  back?: () => void
  action?: ReactNode
}) {
  const screen = useScreen()
  const text = useContext(RoomText)
  return (
    <section className="cp-onboarding-panel" data-place={place} data-leaving={screen.leaving || undefined}>
      <h1 key={title} className="cp-onboarding-title" aria-label={title}>
        {headlineParts(title, text.locale).map((word, w) => (
          <span key={w} className="cp-onboarding-word" aria-hidden>
            {word.letters.map((letter, l) => (
              <span key={l} style={rise(word.start + l)}>
                {letter}
              </span>
            ))}
          </span>
        ))}
      </h1>
      {sub && (
        <p className="cp-onboarding-sub cp-onboarding-in" style={rise(3)}>
          {sub}
        </p>
      )}
      {children && <div className="cp-onboarding-content">{children}</div>}
      {(back || action) && (
        <div className="cp-onboarding-actions cp-onboarding-in" style={rise(6)}>
          {back && (
            <button type="button" className="cp-onboarding-back" onClick={back} aria-label={text.back}>
              <svg
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="2.2"
                strokeLinecap="round"
                strokeLinejoin="round"
                aria-hidden
              >
                <path d="M14.5 5.5L8 12l6.5 6.5" />
              </svg>
            </button>
          )}
          {action}
        </div>
      )}
    </section>
  )
}

function StepButton({
  children,
  onClick,
  disabled,
  busy,
  glass,
  small,
}: {
  children: ReactNode
  onClick(): void
  disabled?: boolean
  busy?: boolean
  glass?: boolean
  small?: boolean
}) {
  return (
    <button
      type="button"
      className="cp-onboarding-button"
      data-glass={glass || undefined}
      data-small={small || undefined}
      onClick={onClick}
      disabled={disabled || busy}
    >
      {busy && <span className="cp-onboarding-spinner" aria-hidden />}
      {children}
    </button>
  )
}

function CardGroup({ title, children, place }: { title?: string; children: ReactNode; place: number }) {
  return (
    <>
      {title && (
        <p className="cp-onboarding-group-title cp-onboarding-in" style={rise(place)}>
          {title}
        </p>
      )}
      <div className="cp-onboarding-group cp-onboarding-in" style={rise(place)}>
        {children}
      </div>
    </>
  )
}

function StepRow({
  title,
  detail,
  value,
  accessory,
  onClick,
  link,
  wrap,
  live,
}: {
  title: string
  detail?: string
  value?: string
  accessory?: ReactNode
  onClick?: () => void
  link?: boolean
  wrap?: boolean
  /** 目前選用／已完成：琥珀左條。 */
  live?: boolean
}) {
  const content = (
    <>
      <span className="cp-onboarding-row-text">
        <b title={title}>{title}</b>
        {detail && <span>{detail}</span>}
      </span>
      {value && <span className="cp-onboarding-row-value">{value}</span>}
      {accessory}
    </>
  )
  return onClick ? (
    <button
      type="button"
      className="cp-onboarding-row"
      data-link={link || undefined}
      data-wrap={wrap || undefined}
      data-live={live || undefined}
      onClick={onClick}
    >
      {content}
    </button>
  ) : (
    <div className="cp-onboarding-row" data-wrap={wrap || undefined} data-live={live || undefined}>
      {content}
    </div>
  )
}

function TickMark({ done }: { done?: boolean }) {
  return (
    <svg
      className="cp-onboarding-tick"
      data-done={done || undefined}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2.6"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden
    >
      <path d="M5 12.5l4.5 4.5L19 7.5" />
    </svg>
  )
}

function CrossMark() {
  return (
    <svg
      className="cp-onboarding-tick"
      data-cross
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2.6"
      strokeLinecap="round"
      aria-hidden
    >
      <path d="M7 7l10 10" />
      <path d="M17 7L7 17" />
    </svg>
  )
}

function StateDot({ tone }: { tone: 'good' | 'bad' | 'busy' | 'idle' }) {
  return <i className="cp-onboarding-status" data-tone={tone} aria-hidden />
}

function StepNote({ tone, children }: { tone?: 'bad' | 'calm'; children: ReactNode }) {
  return (
    <p className="cp-onboarding-note cp-onboarding-in" data-tone={tone} style={rise(5)}>
      <span>{children}</span>
    </p>
  )
}

function Spinner() {
  return <span className="cp-onboarding-spinner cp-onboarding-row-spinner" aria-hidden />
}

/** 地圖製作進度：大百分比、進度條、逐階段清單，階段開始才加入，完成打勾。 */
function BuildProgress({ shown, stage, finished }: { shown: number; stage: MapStage | null; finished: boolean }) {
  const words = useWords()
  const reached = finished ? MAP_STAGES.length - 1 : MAP_STAGES.findIndex((known) => known.stage === stage)
  return (
    <div className="cp-onboarding-build cp-onboarding-in" style={rise(4)}>
      <span className="cp-onboarding-percent">{percent(words, finished ? 1 : shown)}</span>
      <i className="cp-onboarding-bar" aria-hidden>
        <i style={{ transform: `scaleX(${finished ? 1 : shown})` }} />
      </i>
      <ol className="cp-onboarding-stages">
        {MAP_STAGES.slice(0, reached + 1).map(({ stage: each }, at) => {
          const over = finished || at < reached
          return (
            <li key={each} data-now={!over || undefined}>
              {over ? <TickMark done /> : <i className="cp-onboarding-working" aria-hidden />}
              <span>{over ? words.map.stages[each].done : words.map.stages[each].now}</span>
            </li>
          )
        })}
      </ol>
    </div>
  )
}

const KEY_CAPS: { value: KeyPreset; cap: (words: Words) => ReactNode }[] = [
  { value: 'leftAlt', cap: (words) => <span className="cp-onboarding-cap">{words.controls.alt}</span> },
  { value: 'rightCtrl', cap: (words) => <span className="cp-onboarding-cap">{words.controls.ctrl}</span> },
  { value: 'mouseBack', cap: () => <MouseGlyph side="back" /> },
  { value: 'mouseForward', cap: () => <MouseGlyph side="forward" /> },
]

function MouseGlyph({ side }: { side: 'back' | 'forward' }) {
  return (
    <svg
      className="cp-onboarding-mouse"
      viewBox="0 0 26 40"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.6"
      aria-hidden
    >
      <rect x="3" y="1.5" width="21" height="37" rx="10.5" />
      <path d="M13.5 1.5v11" />
      <rect className="side" x="0.5" y={side === 'back' ? 19 : 11} width="4" height="6" rx="2" stroke="none" />
    </svg>
  )
}

/** 操作鍵四選一鍵帽，已選者琥珀標示。 */
function KeyPicker({
  value,
  disabled,
  place,
  choose,
}: {
  value: KeyCode
  disabled?: boolean
  place: number
  choose(key: KeyCode): void
}) {
  const words = useWords()
  return (
    <div className="cp-onboarding-keys cp-onboarding-in" style={rise(place)}>
      {KEY_CAPS.map((key) => (
        <button
          type="button"
          key={key.value}
          className="cp-onboarding-key"
          data-chosen={KEY_PRESETS[key.value] === value || undefined}
          disabled={disabled}
          onClick={() => choose(KEY_PRESETS[key.value])}
        >
          {key.cap(words)}
          {words.controls.keys[key.value]}
        </button>
      ))}
    </div>
  )
}

function Toggle({
  on,
  disabled,
  label,
  change,
}: {
  on: boolean
  disabled?: boolean
  label: string
  change(on: boolean): void
}) {
  return (
    <button
      type="button"
      role="switch"
      className="cp-onboarding-switch"
      aria-checked={on}
      aria-label={label}
      data-on={on || undefined}
      disabled={disabled}
      onClick={() => change(!on)}
    >
      <i aria-hidden />
    </button>
  )
}

function TickBox({ on, label, change }: { on: boolean; label: string; change(on: boolean): void }) {
  return (
    <button
      type="button"
      role="checkbox"
      className="cp-onboarding-check"
      aria-checked={on}
      aria-label={label}
      data-on={on || undefined}
      onClick={() => change(!on)}
    >
      {on && (
        <svg
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="3"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden
        >
          <path d="M6 12.5l4 4L18 8" />
        </svg>
      )}
    </button>
  )
}
