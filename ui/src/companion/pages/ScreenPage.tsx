import type { ReactNode } from 'react'
import { BRAND } from '../brand'
import { banner } from '../room/room'
import { Panel } from '../room/parts'
import { GLOW, useScreenAt } from '../room/screen'
import { GAME_KINDS, GAME_NAMES } from '../setup'
import { setYestplayOpen } from '../useHostStatus'
import type { CoachSpeakers, FrameRate } from '../useSettings'
import { type PageProps, screenState } from './page'
import './ScreenPage.css'

/**
 * YestPlay companion 重寫（第 3 批最後一頁）：卡車螢幕。
 *
 * YestPlay 現在在哪裡（標題與副題）、在卡車螢幕上顯示 YestPlay
 * 還是卡車原有螢幕、以及 YestPlay 到遊戲再到螢幕的連線狀態；
 * 預覽螢幕顯示 Home（原有螢幕時顯示儀表板），並以橫幅說同一
 * 件事。行為與原頁逐項一致，不多不少：
 * - 顯示開關等駕駛室頁面回報目前狀態才可用，螢幕未在繪製時
 *   停用；按下即呼叫 setYestplayOpen，失敗只記錄錯誤。開啟
 *   邏輯原封不動（紅線），本頁只做顯示與觸發。
 * - 連線三行：背景服務、遊戲、卡車螢幕，狀態點與數值判定
 *   沿用原頁（錯誤／執行中／啟動中、已連線／未執行、不支援／
 *   fps／不在視野內）。
 * - 幀率 30／60 二選一，選中即寫入設定保存；顯示卡多於一張
 *   才出現選擇（自動或指定一張，使用中的標明）；巴士喇叭
 *   駕駛／乘客二選一，不在巴士中時整組停用並換說明文案。
 * - 遊戲以系統管理員身分執行、背景服務錯誤時顯示紅色說明。
 * - 文案全用語言系統既有鍵，43 種語言自動跟隨，零新增文案。
 * 不再借用 room 的 Group／Row／Note／Status／Switch／Tick，
 * 改自家卡片排版；冷藏主卡內容（標誌、版本、冷藏原生入中控）
 * 保留，改本頁樣式。
 */

export function ScreenPage({ status, settings, setup, cw }: PageProps) {
  const w = cw.screen
  const state = screenState(status)
  // 駕駛室頁面回報後才知道目前開關狀態（狀態由它持有）：開關先等它。
  const open = status?.yestplayOpen ?? null
  useScreenAt(
    state === 'original' ? 'dashboard' : 'home',
    GLOW.home,
    state === 'live'
      ? banner(w.banners.live)
      : state === 'original'
        ? banner(w.banners.original)
        : state === 'unsupported'
          ? banner(w.banners.unsupported)
          : state === 'notInCab'
            ? banner(w.banners.notInCab)
            : state === 'noGame'
              ? banner(w.banners.noGame, true)
              : null,
  )
  const fps = status?.framesPerSecond ?? 0
  // 已連線的遊戲；否則已設定的遊戲（再否則兩款都列）。
  const kinds = status?.game ? [status.game] : setup.games.length ? setup.games.map((game) => game.kind) : GAME_KINDS
  const gameName = kinds.map((kind) => GAME_NAMES[kind]).join(' · ')
  return (
    <Panel place="page" title={w.titles[state]} sub={w.subs[state]}>
      <div className="cp-screen">
        <section className="cp-screen-hero">
          <img src={BRAND.logo} alt="" />
          <div className="cp-screen-hero-text">
            <small>
              {BRAND.name} {BRAND.byline} · {BRAND.version}
            </small>
            <b>{cw.brand.reeferTitle}</b>
            <p>{cw.brand.reeferText}</p>
          </div>
          <span className="cp-screen-hero-flake" aria-hidden="true">
            ❄
          </span>
        </section>

        <section className="cp-screen-card" data-live={open || undefined}>
          <div className="cp-screen-row">
            <div className="cp-screen-row-text">
              <b>{w.show}</b>
              <span>{w.showDetail}</span>
            </div>
            <button
              type="button"
              role="switch"
              className="cp-screen-switch"
              aria-checked={open ?? false}
              aria-label={w.show}
              data-on={open || undefined}
              disabled={open === null || !status?.screenDrawing}
              onClick={() => {
                setYestplayOpen(!(open ?? false)).catch((error: unknown) =>
                  console.error('YestPlay could not be switched', error),
                )
              }}
            >
              <i />
            </button>
          </div>
        </section>

        <section className="cp-screen-card">
          <h2 className="cp-screen-heading">{w.connection}</h2>
          <StatusRow
            title={w.engine}
            value={status?.error ? cw.values.failed : status ? w.engineRunning : w.engineStarting}
            tone={status?.error ? 'bad' : status ? 'good' : 'busy'}
          />
          <StatusRow
            title={gameName}
            value={status?.gameConnected ? w.gameConnected : w.gameNotRunning}
            tone={status?.gameConnected ? 'good' : 'idle'}
          />
          <StatusRow
            title={w.truckScreen}
            value={
              state === 'unsupported'
                ? w.screenUnsupported
                : status?.screenDrawing
                  ? w.screenLive.replace('{fps}', String(fps))
                  : w.screenNotInView
            }
            tone={
              state === 'unsupported'
                ? 'idle'
                : status?.screenDrawing
                  ? 'good'
                  : status?.gameConnected
                    ? 'busy'
                    : 'idle'
            }
          />
        </section>

        {status?.gameElevated && (
          <p className="cp-screen-note" data-tone="bad">
            <b>{w.elevated.title}</b> {w.elevated.text}
          </p>
        )}

        <FrameRateChooser settings={settings} cw={cw} />
        <GpuChooser status={status} settings={settings} cw={cw} />
        <CoachChooser status={status} settings={settings} cw={cw} />

        {status?.error && (
          <p className="cp-screen-note" data-tone="bad">
            {status.error}
          </p>
        )}
      </div>
    </Panel>
  )
}

/** 連線狀態一行：名稱、數值、狀態點（好／忙／壞／閒）。 */
function StatusRow({ title, value, tone }: { title: string; value: string; tone: 'good' | 'bad' | 'busy' | 'idle' }) {
  return (
    <div className="cp-screen-row">
      <div className="cp-screen-row-text">
        <b title={title}>{title}</b>
      </div>
      <span className="cp-screen-value">{value}</span>
      <i className="cp-screen-dot" data-tone={tone} aria-hidden="true" />
    </div>
  )
}

/** 一個可選項目：標題、說明，選中時琥珀左條加勾（目前狀態）。 */
function Choice({
  title,
  detail,
  chosen,
  disabled,
  choose,
}: {
  title: string
  detail?: string
  chosen: boolean
  disabled?: boolean
  choose(): void
}) {
  return (
    <button
      type="button"
      className="cp-screen-choice"
      data-chosen={chosen || undefined}
      aria-pressed={chosen}
      disabled={disabled}
      onClick={choose}
    >
      <span className="cp-screen-row-text">
        <b title={title}>{title}</b>
        {detail && <span>{detail}</span>}
      </span>
      {chosen && (
        <svg
          className="cp-screen-tick"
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
      )}
    </button>
  )
}

/** 選擇組卡片：分區標題加選項列，停用時整組退灰。 */
function ChoiceCard({ title, disabled, children }: { title: string; disabled?: boolean; children: ReactNode }) {
  return (
    <section className="cp-screen-card" data-disabled={disabled || undefined}>
      <h2 className="cp-screen-heading">{title}</h2>
      {children}
    </section>
  )
}

/**
 * 駕駛室頁面畫面送到遊戲的頻率。60 是既定預設；30 較省效能，
 * 適合較弱的電腦。本分支不提供顯示器更新率選項：擷取與地圖
 * 節奏都要重新設計，否則不誠實。
 */
function FrameRateChooser({ settings: state, cw }: Pick<PageProps, 'settings' | 'cw'>) {
  const w = cw.screen
  const { settings, update } = state
  if (!settings) return null
  const chosen = settings.screen.frameRate
  const choose = (frameRate: FrameRate) => {
    if (frameRate !== chosen) void update({ ...settings, screen: { ...settings.screen, frameRate } })
  }
  return (
    <ChoiceCard title={w.frameRate}>
      <Choice
        title={w.frameRate30}
        detail={w.frameRate30Detail}
        chosen={chosen === 'fps30'}
        choose={() => choose('fps30')}
      />
      <Choice
        title={w.frameRate60}
        detail={w.frameRate60Detail}
        chosen={chosen === 'fps60'}
        choose={() => choose('fps60')}
      />
    </ChoiceCard>
  )
}

/**
 * YestPlay 螢幕在哪張顯示卡上繪製：自動（與遊戲相同的一張），
 * 或玩家在卡頓時指定一張；使用中的一張標明，改選會在所選
 * 顯示卡上重新啟動螢幕。只有多於一張卡可選時才出現。
 */
function GpuChooser({ status, settings: state, cw }: Pick<PageProps, 'status' | 'settings' | 'cw'>) {
  const w = cw.screen
  const { settings, update } = state
  const adapters = status?.adapters ?? []
  if (!settings || adapters.length < 2) return null
  const chosen = adapters.some((adapter) => adapter.id === settings.graphics.gpu) ? settings.graphics.gpu : null
  const choose = (gpu: string | null) => {
    if (gpu !== settings.graphics.gpu) void update({ ...settings, graphics: { gpu } })
  }
  return (
    <>
      <ChoiceCard title={cw.about.gpu}>
        <Choice title={w.gpuAuto} detail={w.gpuAutoDetail} chosen={chosen === null} choose={() => choose(null)} />
        {adapters.map((adapter) => (
          <Choice
            key={adapter.id}
            title={adapter.name}
            detail={adapter.name === status?.cabAdapter ? w.gpuInUse : undefined}
            chosen={chosen === adapter.id}
            choose={() => choose(adapter.id)}
          />
        ))}
      </ChoiceCard>
      <p className="cp-screen-note">{w.gpuNote}</p>
    </>
  )
}

/**
 * 巴士哪組喇叭播放：駕駛座旁的一對，或乘客座位上方的全部
 * 喇叭，如真實巴士有駕駛艙與乘客兩套系統。在這裡選，不在
 * 駕駛室選；乘客喇叭多個同時播放，處理器較弱時有感，說明
 * 寫明所駕巴士的實際數量（主機回報）。不在巴士中時整組停用。
 */
function CoachChooser({ status, settings: state, cw }: Pick<PageProps, 'status' | 'settings' | 'cw'>) {
  const w = cw.screen
  const { settings, update } = state
  if (!settings) return null
  const chosen = settings.sound.coach
  const count = status?.coachSpeakers ?? null
  const off = count === null
  const choose = (coach: CoachSpeakers) => {
    if (coach !== chosen) void update({ ...settings, sound: { ...settings.sound, coach } })
  }
  return (
    <>
      <ChoiceCard title={w.coachSpeakers} disabled={off}>
        <Choice
          title={w.coachDriver}
          detail={w.coachDriverDetail}
          chosen={chosen === 'driver'}
          disabled={off}
          choose={() => choose('driver')}
        />
        <Choice
          title={w.coachPassengers}
          detail={w.coachPassengersDetail}
          chosen={chosen === 'passengers'}
          disabled={off}
          choose={() => choose('passengers')}
        />
      </ChoiceCard>
      <p className="cp-screen-note" data-disabled={off || undefined}>
        {off ? w.coachNoteAny : w.coachNote.replace('{n}', String(count))}
      </p>
    </>
  )
}
