import { useEffect, useState, type ReactNode } from 'react'
import { Panel } from '../room/parts'
import { banner, explain, gameSummary, useGameRunning, useWords } from '../room/room'
import { ownName } from '../languages'
import { GLOW, useScreen, useScreenAt } from '../room/screen'
import { checkGame, GAME_KINDS, GAME_NAMES, type GameInfo, type InstallReport, installIntoGame } from '../setup'
import { allChecked, type PageProps, useGameCheck } from './page'
import './Setup.css'

/**
 * YestPlay companion 重寫（第 5 批安裝組）：安裝設定頁。
 * 每個已設定遊戲的資料夾、版本與插件狀態，未設定遊戲的
 * 安裝入口，重新安裝，以及語言／教學／卸載入口。行為與
 * 原頁逐項一致：檢查期間預覽螢幕掃描、安裝中與完成橫幅、
 * 逐遊戲依序安裝（一款未能完成即停下）、需要管理員或被
 * Windows 拒絕時按鈕改為以管理員身分、遊戲運作中停用
 * 安裝、安裝後重新檢查並重啟預覽。安裝邏輯在 setup.ts，
 * 本頁只顯示與觸發；文案全用語言系統既有鍵，43 語言跟隨。
 * Panel 外殼保留與其他頁一致，卡片排版自家實現。
 */
export function Setup(props: PageProps) {
  const { setup, refreshSetup, cw, checked, uninstall, tutorial, chooseLanguage, settings } = props
  const screen = useScreen()
  const words = useWords()
  const w = cw.setup
  const error = useGameCheck(props)
  const running = useGameRunning()
  const [installing, setInstalling] = useState(false)
  // 每款遊戲重新安裝的結果，以資料夾分辨。
  const [reports, setReports] = useState<Record<string, InstallReport>>({})
  const [installError, setInstallError] = useState<string | null>(null)
  const games = setup.games
  const checkedAll = allChecked(props)
  const done = games.length > 0 && games.every((game) => reports[game.dir]?.done)

  useEffect(() => {
    screen.scan(!checkedAll && !error)
    return () => screen.scan(false)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [checkedAll, error])
  useScreenAt(
    'home',
    checkedAll ? GLOW.home : GLOW.scan,
    installing
      ? banner({ ...words.install.banners.installing, text: words.install.plugin }, true)
      : done
        ? banner({ title: w.reinstalled, text: words.install.pluginDetail })
        : checkedAll
          ? banner(w.checked)
          : error
            ? null
            : banner(w.checking, true),
  )

  // 找到但未設定的遊戲：每種取第一個找到的安裝。
  const notSetUp = GAME_KINDS.filter((kind) => !games.some((game) => game.kind === kind))
    .map((kind) => setup.found.find((game) => game.kind === kind))
    .filter((game): game is GameInfo => !!game)

  // 逐款裝入（into 為要裝的遊戲），一款未能完成（Windows
  // 權限、遊戲使用中）即停在該款。
  const reinstall = async (administrator: boolean, into: GameInfo[] = games) => {
    setInstalling(true)
    setInstallError(null)
    try {
      let all = true
      for (const game of into) {
        const result = await installIntoGame(game.dir, administrator)
        setReports((known) => ({ ...known, [game.dir]: result }))
        if (!result.done) {
          all = false
          break
        }
        // 裝完重新檢查插件與 MOD 現況。
        checkGame(game.dir).then(
          (check) => checked(game.dir, check),
          () => {},
        )
      }
      // 先前未設定的遊戲現已設定。
      if (into.some((game) => !games.includes(game))) refreshSetup()
      if (all) screen.reboot()
    } catch (e) {
      setInstallError(explain(words, e))
    } finally {
      setInstalling(false)
    }
  }

  // 指出下一步的報告：第一款未完成的。
  const waiting =
    [...games, ...notSetUp].map((game) => reports[game.dir]).find((report) => report && !report.done) ?? null
  const plugin = waiting?.plugin
  const asAdministrator = plugin?.state === 'needsAdministrator' || plugin?.state === 'declined'
  return (
    <Panel
      place="page"
      title={w.title}
      sub={w.sub}
      action={
        games.length > 0 && (
          <button
            type="button"
            className="cp-setup-action"
            onClick={() => reinstall(asAdministrator)}
            disabled={installing || running !== false}
          >
            {installing && <i className="cp-setup-spinner" aria-hidden />}
            {asAdministrator ? words.install.asAdministrator : w.reinstall}
          </button>
        )
      }
    >
      <div className="cp-setup">
        {games.map((game) => (
          <GameSetUp key={game.dir} game={game} titled={games.length + notSetUp.length > 1} {...props} error={error} />
        ))}
        {notSetUp.map((game) => (
          <section key={game.dir} className="cp-setup-card">
            <h3 className="cp-setup-heading">{GAME_NAMES[game.kind]}</h3>
            <InfoRow title={w.folder} detail={game.dir} />
            <LinkRow
              title={words.install.install}
              disabled={installing || running !== false}
              onClick={() => reinstall(asAdministrator, [game])}
            />
          </section>
        ))}
        {running && (
          <Note>
            <b>{w.closeGame.title}</b> {w.closeGame.text}
          </Note>
        )}
        {plugin?.state === 'needsAdministrator' && (
          <Note>
            <b>{words.install.needsAdministrator.title}</b> {words.install.needsAdministrator.text}
          </Note>
        )}
        {plugin?.state === 'declined' && (
          <Note>
            <b>{words.install.declined.title}</b> {words.install.declined.text}
          </Note>
        )}
        {plugin?.state === 'inUse' && (
          <Note>
            <b>{words.install.inUse.title}</b> {words.install.inUse.text}
          </Note>
        )}
        {plugin?.state === 'failed' && (
          <Note bad>
            <b>{words.install.pluginFailed}</b> {explain(words, plugin.error)}
          </Note>
        )}
        {waiting?.modError && (
          <Note bad>
            <b>{words.install.modFailed}</b> {explain(words, waiting.modError)}
          </Note>
        )}
        {(installError ?? error) && <Note bad>{installError ?? error}</Note>}
        <section className="cp-setup-card">
          <LinkRow
            title={w.language}
            value={settings.settings?.language ? ownName(settings.settings.language) : w.languageAutomatic}
            onClick={chooseLanguage}
          />
          <LinkRow title={w.tutorial} onClick={tutorial} />
          <LinkRow title={cw.uninstall.row} danger onClick={uninstall} />
        </section>
      </div>
    </Panel>
  )
}

/** 一款已設定遊戲：資料夾、版本、插件狀態與檢查發現的問題。
 * 有兩款時以遊戲名為題。 */
function GameSetUp({
  game,
  titled,
  checks,
  cw,
  error,
}: PageProps & { game: GameInfo; titled: boolean; error: string | null }) {
  const words = useWords()
  const w = cw.setup
  const check = checks[game.dir]
  const pluginState = check?.plugin
  return (
    <>
      <section className="cp-setup-card" data-live={pluginState === 'current' || undefined}>
        <h3 className="cp-setup-heading">{titled ? GAME_NAMES[game.kind] : w.game}</h3>
        <InfoRow title={w.folder} detail={game.dir} />
        <InfoRow
          title={words.check.version}
          detail={gameSummary(words, game)}
          accessory={game.tested ? <Tick /> : undefined}
        />
        <InfoRow
          title={w.plugin}
          detail={words.install.pluginDetail}
          value={pluginState ? w.pluginStates[pluginState] : undefined}
          accessory={
            !check && !error ? (
              <i className="cp-setup-spinner" aria-hidden />
            ) : pluginState === 'current' ? (
              <Tick />
            ) : (
              <i className="cp-setup-dot" data-tone={pluginState === 'missing' ? 'bad' : 'idle'} aria-hidden />
            )
          }
        />
      </section>
      {check?.modProblem && (
        <Note bad>
          <b>{words.check.cantInstall}</b> {check.modProblem}
        </Note>
      )}
      {check?.otherApps.includes('ymnOne') && (
        <Note bad>
          <b>{words.check.otherCarPlay.title}</b> {words.check.otherCarPlay.text}
        </Note>
      )}
    </>
  )
}

function InfoRow({
  title,
  detail,
  value,
  accessory,
}: {
  title: string
  detail?: string
  value?: string
  accessory?: ReactNode
}) {
  return (
    <div className="cp-setup-row">
      <span className="cp-setup-row-text">
        <b>{title}</b>
        {detail && <span>{detail}</span>}
      </span>
      {value && <span className="cp-setup-value">{value}</span>}
      {accessory}
    </div>
  )
}

function LinkRow({
  title,
  value,
  danger,
  disabled,
  onClick,
}: {
  title: string
  value?: string
  danger?: boolean
  disabled?: boolean
  onClick(): void
}) {
  return (
    <button
      type="button"
      className="cp-setup-row cp-setup-link"
      data-danger={danger || undefined}
      disabled={disabled}
      onClick={onClick}
    >
      <span className="cp-setup-row-text">
        <b>{title}</b>
      </span>
      {value && <span className="cp-setup-value">{value}</span>}
      <span className="cp-setup-chevron" aria-hidden>
        ›
      </span>
    </button>
  )
}

function Note({ bad, children }: { bad?: boolean; children: ReactNode }) {
  return (
    <p className="cp-setup-note" data-tone={bad ? 'bad' : undefined}>
      {children}
    </p>
  )
}

function Tick() {
  return (
    <svg className="cp-setup-tick" viewBox="0 0 20 20" aria-hidden>
      <path
        d="M4 10.5 8.2 14.5 16 5.5"
        fill="none"
        stroke="currentColor"
        strokeWidth="2.4"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  )
}
