import { useEffect, useState, type ReactNode } from 'react'
import { banner, explain, useGameRunning, useWords } from '../room/room'
import { useScreen } from '../room/screen'
import { leavePc, removeData, type UninstallReport, uninstallFromGame } from '../setup'
import type { CompanionWords } from './words'
import './UninstallSheet.css'

/** 每步完成勾號跟隨上一步的間隔。 */
const TICK_MS = 380
/** 螢幕告別後變暗的等待。 */
const GOODBYE_MS = 1700
/** 螢幕變暗、房間淡出後 YestPlay 退出的等待。 */
const FAREWELL_MS = 1900

const STEPS = ['profiles', 'plugin', 'data'] as const

/**
 * YestPlay companion 重寫（第 5 批安裝組）：卸載彈窗。
 * 行為與原彈窗逐項一致：說明移除範圍、可選保留設定與地圖、
 * 遊戲運作中停用確認、需要管理員時按鈕改為以管理員身分、
 * 卸載中三步逐一打勾、完成後螢幕告別變暗、房間淡出、
 * YestPlay 離開電腦並退出（leavePc）。刪除邏輯在 setup.ts，
 * 本彈窗只顯示與觸發；忙碌或完成後不可點遮罩關閉。
 * 文案全用語言系統既有鍵，43 語言跟隨。
 */
export function UninstallSheet({
  cw,
  close,
  farewell,
}: {
  cw: CompanionWords
  close(): void
  /** 房間淡出：YestPlay 正在離開。 */
  farewell(): void
}) {
  const w = cw.uninstall
  const screen = useScreen()
  const words = useWords()
  const running = useGameRunning()
  const [keep, setKeep] = useState(false)
  const [working, setWorking] = useState(false)
  const [report, setReport] = useState<UninstallReport | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [ticked, setTicked] = useState(0)
  const done = report?.done ?? false

  // 完成：三步逐一打勾，螢幕告別變暗，YestPlay 離開。
  useEffect(() => {
    if (!done) return
    const timers = STEPS.map((_, at) => window.setTimeout(() => setTicked(at + 1), (at + 1) * TICK_MS))
    const end = STEPS.length * TICK_MS
    timers.push(window.setTimeout(() => screen.banner(banner(w.banners.done)), end))
    timers.push(
      window.setTimeout(() => {
        screen.banner(null)
        screen.send({ type: 'power', on: false })
        farewell()
      }, end + GOODBYE_MS),
    )
    timers.push(
      window.setTimeout(() => leavePc(keep).catch((e: unknown) => setError(String(e))), end + GOODBYE_MS + FAREWELL_MS),
    )
    return () => timers.forEach(window.clearTimeout)
    // 完成時只跑一次。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [done])

  const uninstall = async (administrator: boolean) => {
    setWorking(true)
    setError(null)
    screen.banner(banner(w.banners.working, true))
    try {
      const result = await uninstallFromGame(administrator)
      // 已離開遊戲：YestPlay 自家資料即時移除（地圖與瀏覽器
      // 登入資料需時），在任何完成訊息之前。
      if (result.done) await removeData(keep)
      setReport(result)
      if (!result.done) screen.banner(null)
    } catch (e) {
      setError(String(e) === 'gameRunning' ? null : explain(words, e))
      screen.banner(null)
    } finally {
      setWorking(false)
    }
  }

  const plugin = report?.plugin
  const asAdministrator = plugin?.state === 'needsAdministrator' || plugin?.state === 'declined'
  const busy = working || done
  const finished = done && ticked === STEPS.length
  return (
    <div className="cp-uninstall-veil" onClick={busy ? undefined : close}>
      <section
        className="cp-uninstall"
        role="dialog"
        aria-modal="true"
        aria-label={w.title}
        onClick={(event) => event.stopPropagation()}
      >
        <h2>{finished ? w.doneTitle : w.title}</h2>
        <p>{finished ? w.doneSub : w.text}</p>
        {busy ? (
          <ol className="cp-uninstall-steps">
            {STEPS.map((step, at) => (
              <li key={step} data-now={(!done && at === 0) || (done && at === ticked) || undefined}>
                {at < ticked ? <Tick /> : <i className="cp-uninstall-working" aria-hidden />}
                <span>{w.steps[step]}</span>
              </li>
            ))}
          </ol>
        ) : (
          <div className="cp-uninstall-keep">
            <span className="cp-uninstall-keep-text">
              <b>{w.keep}</b>
              <span>{w.keepDetail}</span>
            </span>
            <button
              type="button"
              className="cp-uninstall-switch"
              role="switch"
              aria-checked={keep}
              aria-label={w.keep}
              data-on={keep || undefined}
              onClick={() => setKeep(!keep)}
            >
              <i aria-hidden />
            </button>
          </div>
        )}
        {running && !busy && (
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
            <b>{w.closeGame.title}</b> {w.closeGame.text}
          </Note>
        )}
        {plugin?.state === 'failed' && <Note bad>{explain(words, plugin.error)}</Note>}
        {report?.modError && <Note bad>{report.modError}</Note>}
        {report && report.profilesFailed > 0 && (
          <Note>{w.profilesFailed.replace('{n}', String(report.profilesFailed))}</Note>
        )}
        {error && <Note bad>{error}</Note>}
        {!done && (
          <div className="cp-uninstall-actions">
            <button type="button" className="cp-uninstall-button" onClick={close} disabled={working}>
              {w.cancel}
            </button>
            <button
              type="button"
              className="cp-uninstall-button"
              data-danger
              onClick={() => uninstall(asAdministrator)}
              disabled={working || running !== false}
            >
              {working && <i className="cp-uninstall-spinner" aria-hidden />}
              {asAdministrator ? w.asAdministrator : w.confirm}
            </button>
          </div>
        )}
      </section>
    </div>
  )
}

function Note({ bad, children }: { bad?: boolean; children: ReactNode }) {
  return (
    <p className="cp-uninstall-note" data-tone={bad ? 'bad' : undefined}>
      {children}
    </p>
  )
}

function Tick() {
  return (
    <svg className="cp-uninstall-tick" viewBox="0 0 20 20" aria-hidden>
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
