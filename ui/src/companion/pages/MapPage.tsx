import { useContext, useState, type ReactNode } from 'react'
import { hvtMapMessage } from '../../cabin/maps/blockedMap'
import { etaLabel } from '../mapEta'
import { count, fill, list, percent, type Words } from '../onboarding/words'
import { banner, WordsContext } from '../room/room'
import { Panel } from '../room/parts'
import { GLOW, useScreenAt } from '../room/screen'
import { GAME_NAMES, type ProfileCheck, prepareMapsAgain } from '../setup'
import type { MapStage, MapStatus, ProfileMap } from '../useHostStatus'
import { memoryNote, type PageProps, useGameCheck } from './page'
import { type MapChoice, PrepareMapsSheet } from './PrepareMapsSheet'
import './MapPage.css'

/**
 * YestPlay companion 重寫（第 4 批地圖組）：地圖頁。
 *
 * 行為與原頁逐項一致：地圖狀態標題、重新準備（多張地圖先選）、
 * 製作進度與階段、基礎層同步說明、就緒日期、等遊戲／等記憶體／
 * 失敗／不支援說明、效能模式三檔（低配／平衡／高配，連動建築、
 * 快速準備與幀率）、立體建築／道路／加快準備開關、逐遊戲玩家
 * 檔案地圖狀態（含 TruckersMP 與 ProMods）、雙存檔共用基礎層
 * 進度同步、預覽螢幕停在 Home 以橫幅顯示狀態（避免 WebGL 地圖
 * 在 companion 渲染器崩潰，原判定保留）。
 * 文案全用語言系統既有鍵，43 種語言跟隨（效能文案已入語言
 * 系統），零新增文案；ETA 標籤語言中立。不再借用 room 的
 * Group／Row／Note／Switch／Tick／MapProgress／ProfileRow，
 * 改自家卡片排版；Panel 外殼保留與其他頁一致。
 */

const STAGE_ORDER: MapStage[] = ['reading', 'drawing', 'tiles', 'saving']
const BASE_LAYER_SHARE = 0.4

/** 目前遊玩狀態覆蓋較舊的安裝檢查（MOD 剛關閉時頁面即時反映）。 */
function asPlaying(profile: ProfileCheck, live: ProfileMap): ProfileCheck {
  if (live.map === undefined) return profile
  return { ...profile, map: live.map, mapMods: live.mapMods ?? [], unreadable: live.unreadable ?? 0 }
}

/** 玩家檔案所玩地圖的文字說明（原版地圖或獨立地圖，連地圖 MOD）。 */
function mapWords(words: Words, profile: ProfileCheck): string {
  const base = profile.map === 'europe' || profile.map === 'usa' ? words.check.baseMap : profile.map
  return profile.mapMods.length ? fill(words.check.withMods, { map: base, mods: list(words, profile.mapMods) }) : base
}

/**
 * 雙存檔進度同步：排隊等共用基礎層的存檔，顯示正在製作的
 * 基礎層進度（原版除以 0.4 封頂、MOD 乘 0.4、同類等值），
 * 不讓它看似卡住；基礎層完成後原版直接就緒。
 */
function syncedStatus(
  status: MapStatus | undefined,
  building: { done: number; stage: MapStage } | null,
  maps: ProfileMap[],
  live: ProfileCheck,
): MapStatus | undefined {
  if (!building || status?.state !== 'queued') return status
  const making = maps.find((each) => each.status.state === 'building')
  if (!making || (making.map ?? live.map) !== live.map) return status
  const makingMods = (making.mapMods ?? []).length > 0
  const liveMods = live.mapMods.length > 0
  const done =
    !liveMods && makingMods
      ? Math.min(building.done / BASE_LAYER_SHARE, 1)
      : liveMods && !makingMods
        ? building.done * BASE_LAYER_SHARE
        : building.done
  return { state: 'building', done, stage: building.stage }
}

function TickIcon() {
  return (
    <svg
      className="cp-map-tick"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2.6"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M5 12.5l4.5 4.5L19 7.5" />
    </svg>
  )
}

function CrossIcon() {
  return (
    <svg
      className="cp-map-cross"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2.6"
      strokeLinecap="round"
      aria-hidden="true"
    >
      <path d="M7 7l10 10" />
      <path d="M17 7L7 17" />
    </svg>
  )
}

function Card({ title, children, live }: { title?: string; children: ReactNode; live?: boolean }) {
  return (
    <section className="cp-map-card" data-live={live || undefined}>
      {title && <h2 className="cp-map-heading">{title}</h2>}
      {children}
    </section>
  )
}

function Row({
  title,
  detail,
  accessory,
  selected,
  onClick,
}: {
  title: string
  detail?: string
  accessory?: ReactNode
  selected?: boolean
  onClick?: () => void
}) {
  const body = (
    <span className="cp-map-row-inner">
      <span className="cp-map-row-text">
        <b title={title}>{title}</b>
        {detail && <span>{detail}</span>}
      </span>
      {accessory}
    </span>
  )
  return onClick ? (
    <button
      type="button"
      className="cp-map-row"
      data-selected={selected || undefined}
      aria-pressed={selected}
      onClick={onClick}
    >
      {body}
    </button>
  ) : (
    <div className="cp-map-row" data-selected={selected || undefined}>
      {body}
    </div>
  )
}

function Toggle({ on, label, change }: { on: boolean; label: string; change(on: boolean): void }) {
  return (
    <button
      type="button"
      role="switch"
      className="cp-map-switch"
      aria-checked={on}
      aria-label={label}
      data-on={on || undefined}
      onClick={() => change(!on)}
    >
      <i />
    </button>
  )
}

export function MapPage(props: PageProps) {
  const { status, cw, checks, setup, mapProgress } = props
  const { settings, update } = props.settings
  const { words, code } = useContext(WordsContext)
  const w = words.map
  const map = status?.map ?? { state: 'unknown' as const }
  const { building, finished, shown, etaSeconds } = mapProgress
  const [watched, setWatched] = useState(false)
  if (building && !watched) setWatched(true)
  const error = useGameCheck(props)
  const [hvtTitle, hvtText] = [
    ...new Intl.Segmenter(words.locale, { granularity: 'sentence' }).segment(hvtMapMessage(code)),
  ].map((part) => part.segment.trim())

  // 預覽停在 Home：完整 WebGL 地圖在 companion 渲染器曾令原生
  // 程序崩潰；地圖頁本身、進度與設定不受影響（原判定保留）。
  useScreenAt(
    'home',
    GLOW.maps,
    building
      ? {
          title: w.banners.building,
          detail: `${w.stages[building.stage].now} · ${percent(words, shown)}`,
          progress: shown,
        }
      : map.state === 'waitingForGame'
        ? banner(w.banners.waiting)
        : map.state === 'waitingForMemory'
          ? banner(cw.map.memory.banner)
          : map.state === 'notAllowed'
            ? { title: hvtTitle, detail: hvtText }
            : map.state === 'failed'
              ? banner(w.banners.failed)
              : null,
  )

  const title = building
    ? cw.map.titles.building
    : map.state === 'waitingForGame'
      ? cw.map.titles.waiting
      : map.state === 'waitingForMemory'
        ? cw.map.memory.title
        : map.state === 'failed' || map.state === 'notAllowed'
          ? cw.map.titles.failed
          : map.state === 'noGame'
            ? cw.map.titles.noGame
            : cw.map.titles.ready
  const built = status?.mapBuilt

  const [asked, setAsked] = useState(false)
  if (asked && building) setAsked(false)
  const ask = (folders?: string[]) => {
    setAsked(true)
    prepareMapsAgain(folders).then(
      () => setTimeout(() => setAsked(false), 2500),
      () => setAsked(false),
    )
  }

  // 每張地圖只列一次（共用玩家檔案合併），多於一張才讓玩家選。
  const choices: (MapChoice & { names: string[] })[] = []
  for (const each of status?.profileMaps ?? []) {
    if (!each.folder || each.status.state === 'notAllowed') continue
    const game = setup.games.find((candidate) => candidate.kind === each.game)
    const profile = game ? checks[game.dir]?.profiles.find((candidate) => candidate.dir === each.dir) : undefined
    const name = each.truckersmp ? (each.promods ? 'TruckersMP ProMods' : 'TruckersMP') : profile?.name
    if (!name) continue
    const known = choices.find((choice) => choice.folder === each.folder)
    if (known) {
      known.names.push(name)
      known.title = list(words, known.names)
      continue
    }
    const detailMap = profile && !each.truckersmp ? mapWords(words, asPlaying(profile, each)) : words.check.baseMap
    choices.push({
      folder: each.folder,
      names: [name],
      title: name,
      detail: setup.games.length > 1 ? `${GAME_NAMES[each.game]} · ${detailMap}` : detailMap,
    })
  }
  const [picking, setPicking] = useState(false)
  const again = () => (choices.length > 1 ? setPicking(true) : ask())

  const reached =
    !building && finished ? STAGE_ORDER.length - 1 : STAGE_ORDER.findIndex((stage) => stage === building?.stage)
  const eta = etaLabel(etaSeconds)

  const profileRow = (profile: ProfileCheck, state: MapStatus | undefined, leftOut: string[] = []) => {
    if (profile.hvtMap || state?.state === 'notAllowed') {
      return <Row key={profile.dir} title={profile.name} detail={hvtMapMessage(code)} accessory={<CrossIcon />} />
    }
    if (state?.state === 'failed') {
      return <Row key={profile.dir} title={profile.name} detail={state.error} accessory={<CrossIcon />} />
    }
    const unreadable = leftOut.length
      ? ` (${count(words, words.check.unreadable, leftOut.length)}: ${list(words, leftOut)})`
      : profile.unreadable > 0
        ? ` (${count(words, words.check.unreadable, profile.unreadable)})`
        : ''
    const buildingNote = state?.state === 'building' ? ` · ${percent(words, state.done)}` : ''
    const waiting = state !== undefined && state.state !== 'ready'
    return (
      <Row
        key={profile.dir}
        title={profile.name}
        detail={`${mapWords(words, profile)}${unreadable}${buildingNote}`}
        accessory={waiting ? <span className="cp-map-spinner" aria-hidden="true" /> : <TickIcon />}
      />
    )
  }

  return (
    <Panel
      place="page"
      title={title}
      sub={cw.map.sub}
      action={
        map.state !== 'noGame' &&
        map.state !== 'unknown' && (
          <button type="button" className="cp-map-again" onClick={again} disabled={building !== null || asked}>
            {asked && <span className="cp-map-spinner" aria-hidden="true" />}
            {cw.map.prepareAgain}
          </button>
        )
      }
    >
      <div className="cp-map">
        {(building || (watched && finished)) && (
          <Card live={building !== null}>
            <div className="cp-map-progress-head">
              <span className="cp-map-percent">{percent(words, !building && finished ? 1 : shown)}</span>
              {building && eta && <span className="cp-map-eta">{eta}</span>}
            </div>
            <i className="cp-map-bar" aria-hidden="true">
              <i style={{ transform: `scaleX(${!building && finished ? 1 : shown})` }} />
            </i>
            <ol className="cp-map-stages">
              {STAGE_ORDER.slice(0, reached + 1).map((stage, at) => {
                const over = (!building && finished) || at < reached
                return (
                  <li key={stage} data-now={!over || undefined}>
                    {over ? <TickIcon /> : <i className="cp-map-working" aria-hidden="true" />}
                    <span>{over ? w.stages[stage].done : w.stages[stage].now}</span>
                  </li>
                )
              })}
            </ol>
          </Card>
        )}

        {building && (
          <Card live>
            <Row title={cw.map.baseLayer.title} detail={cw.map.baseLayer.detail} />
          </Card>
        )}

        {map.state === 'ready' && !watched && !building && (
          <Card>
            <Row
              title={cw.map.inCab}
              detail={
                built
                  ? cw.map.built.replace(
                      '{date}',
                      new Intl.DateTimeFormat(words.locale, { dateStyle: 'medium' }).format(new Date(built * 1000)),
                    )
                  : cw.map.notBuilt
              }
              accessory={<TickIcon />}
            />
          </Card>
        )}

        {map.state === 'waitingForGame' && (
          <p className="cp-map-note">
            <b>{w.waiting.title}</b> {w.waiting.text}
          </p>
        )}
        {map.state === 'waitingForMemory' && (
          <p className="cp-map-note">
            <b>{cw.map.memory.note.title}</b> {memoryNote(cw, words.locale, map.needed, map.free)}
          </p>
        )}
        {map.state === 'failed' && (
          <p className="cp-map-note" data-tone="bad">
            {map.error}
          </p>
        )}
        {map.state === 'notAllowed' && (
          <p className="cp-map-note" data-tone="bad">
            {hvtMapMessage(code)}
          </p>
        )}

        {settings && (
          <Card title={cw.map.perf.title}>
            {(
              [
                ['low', cw.map.perf.low.title, cw.map.perf.low.detail],
                ['balanced', cw.map.perf.balanced.title, cw.map.perf.balanced.detail],
                ['high', cw.map.perf.high.title, cw.map.perf.high.detail],
              ] as const
            ).map(([mode, modeTitle, detail]) => (
              <Row
                key={mode}
                title={modeTitle}
                detail={detail}
                selected={settings.map.perfMode === mode}
                accessory={settings.map.perfMode === mode ? <TickIcon /> : undefined}
                onClick={() =>
                  update({
                    ...settings,
                    map: { ...settings.map, perfMode: mode, buildings: mode !== 'low', fast: mode === 'high' },
                    screen: { ...settings.screen, frameRate: mode === 'low' ? 'fps30' : 'fps60' },
                  })
                }
              />
            ))}
          </Card>
        )}

        {settings && (
          <Card>
            <Row
              title={cw.map.buildings}
              detail={cw.map.buildingsDetail}
              accessory={
                <Toggle
                  on={settings.map.buildings}
                  label={cw.map.buildings}
                  change={(buildings) => update({ ...settings, map: { ...settings.map, buildings } })}
                />
              }
            />
            <Row
              title={cw.map.roads}
              detail={cw.map.roadsDetail}
              accessory={
                <Toggle
                  on={settings.map.roads}
                  label={cw.map.roads}
                  change={(roads) => update({ ...settings, map: { ...settings.map, roads } })}
                />
              }
            />
            <Row
              title={cw.map.fast}
              detail={cw.map.fastDetail}
              accessory={
                <Toggle
                  on={settings.map.fast}
                  label={cw.map.fast}
                  change={(fast) => update({ ...settings, map: { ...settings.map, fast } })}
                />
              }
            />
          </Card>
        )}

        {(setup.games.length ? setup.games : [null]).map((game, at) => {
          const check = game ? checks[game.dir] : undefined
          const maps = (status?.profileMaps ?? []).filter((each) => !game || each.game === game.kind)
          return (
            <Card
              key={game?.dir ?? `none-${at}`}
              title={game && setup.games.length > 1 ? GAME_NAMES[game.kind] : cw.map.profiles}
            >
              {check ? (
                check.profiles.length ? (
                  <>
                    {check.profiles.map((profile) => {
                      const each = maps.find((candidate) => candidate.dir === profile.dir)
                      const live = each ? asPlaying(profile, each) : profile
                      return profileRow(live, syncedStatus(each?.status, building, maps, live), each?.leftOut)
                    })}
                    {maps
                      .filter((each) => each.truckersmp)
                      .map((each) =>
                        profileRow(
                          {
                            name: each.promods ? 'TruckersMP ProMods' : 'TruckersMP',
                            dir: `${each.dir}#${each.promods ? 'promods' : ''}`,
                            map: each.game === 'ats' ? 'usa' : 'europe',
                            mapMods: [],
                            unreadable: 0,
                            hvtMap: false,
                          },
                          each.status,
                          each.leftOut,
                        ),
                      )}
                  </>
                ) : (
                  <Row title={words.check.noProfiles} detail={words.check.noProfilesDetail} />
                )
              ) : (
                <Row
                  title={error ?? cw.map.checking}
                  accessory={error ? undefined : <span className="cp-map-spinner" aria-hidden="true" />}
                />
              )}
            </Card>
          )
        })}

        {picking && (
          <PrepareMapsSheet
            cw={cw}
            maps={choices}
            close={() => setPicking(false)}
            prepare={(folders) => {
              setPicking(false)
              ask(folders.length === choices.length ? undefined : folders)
            }}
          />
        )}
      </div>
    </Panel>
  )
}
