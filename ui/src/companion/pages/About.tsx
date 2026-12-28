import { useEffect, useState } from 'react'
import { appVersion } from '../bridge'
import { BRAND } from '../brand'
import { diagnosticReport, downloadDiagnosticReport } from '../diagnostics'
import { Button, Panel } from '../room/parts'
import { banner } from '../room/room'
import { GLOW, useScreenAt } from '../room/screen'
import { appLogPlace, hostStatusAgeMs, openCreditPage } from '../useHostStatus'
import { type PageProps, screenState } from './page'
import './About.css'

/** 複製完成提示在預覽螢幕停留的時間（毫秒）。 */
const COPIED_NOTICE_MS = 3200

/**
 * YestPlay companion 重寫第三頁：關於。
 * 版本、製作署名、冷藏中控說明，
 * 以及出問題時查看的即時診斷資料與一鍵複製報告。
 * 版本顯示面分工（與左欄黃色卡核對一致）：
 * 本頁大字版本來自程式本身（appVersion，現行 2.6.0），
 * 製作版本行顯示 BRAND.version（現行 2.6.0-yux2004，與黃色卡同一來源）。
 * 預覽房間螢幕維持 Dashboard，與原頁一致。
 */
export function About({ status, setup, settings, cw }: PageProps) {
  const w = cw.about
  const [version, setVersion] = useState('')
  const [copied, setCopied] = useState(false)
  // 本次執行 app.log 的位置；無法建立時為 null。
  const [appLog, setAppLog] = useState<string | null>(null)

  useEffect(() => {
    appVersion().then(setVersion, () => setVersion(BRAND.version))
    appLogPlace().then(setAppLog, () => setAppLog(null))
  }, [])

  useEffect(() => {
    if (!copied) return
    const timer = window.setTimeout(() => setCopied(false), COPIED_NOTICE_MS)
    return () => window.clearTimeout(timer)
  }, [copied])

  useScreenAt('dashboard', GLOW.dashboard, copied ? banner(w.copied) : null)

  const shownVersion = version || BRAND.version

  const copyReport = () => {
    const text = diagnosticReport({
      version: shownVersion,
      state: screenState(status),
      status,
      games: setup.games,
      settings: settings.settings,
      appLog,
      userAgent: navigator.userAgent,
      hostStatusAgeMs: hostStatusAgeMs(),
    })
    // 剪貼簿被拒（WebView 權限／焦點）時，改存成檔案，不讓報告遺失。
    Promise.resolve()
      .then(() => navigator.clipboard.writeText(text))
      .then(
        () => setCopied(true),
        () => downloadDiagnosticReport(text),
      )
  }

  const readings: Array<{ label: string; value: string; mono?: boolean }> = [
    {
      label: w.frames,
      value: status?.screenDrawing ? w.perSecond.replace('{n}', String(status.framesPerSecond)) : '—',
    },
    { label: w.dropped, value: status ? String(status.droppedTotal) : '—' },
    { label: w.cabGpu, value: status?.cabAdapter ?? '—' },
    { label: w.gameGpu, value: status?.gameAdapter ?? w.waitingForGame },
    { label: w.webview, value: status?.webviewVersion || '—' },
    { label: w.log, value: 'Documents\\YestPlay\\logs\\plugin.log', mono: true },
    { label: w.appLog, value: appLog ?? '—', mono: true },
  ]

  return (
    <Panel
      place="page"
      title={w.title}
      sub={w.sub}
      action={
        <Button glass onClick={copyReport}>
          {w.copy}
        </Button>
      }
    >
      <div className="cp-about">
        <section className="cp-about-hero" aria-label={`${BRAND.name} ${BRAND.byline}`}>
          <div className="cp-about-hero-main">
            <img className="cp-about-logo" src={BRAND.logo} alt="" width={52} height={52} />
            <h2>
              {BRAND.name} <span>{BRAND.byline}</span>
            </h2>
            <div className="cp-about-version">
              <span>{w.version}</span>
              <strong>{shownVersion}</strong>
            </div>
          </div>
          <p className="cp-about-tagline">{cw.brand.tagline}</p>
        </section>

        <section className="cp-about-card cp-about-edition" aria-label={cw.brand.edition}>
          <div className="cp-about-edition-head">
            <h3>{cw.brand.edition}</h3>
          </div>
          <p className="cp-about-build">{BRAND.version}</p>
          <p>{cw.brand.fork}</p>
          <p className="cp-about-credit-links">
            <button type="button" onClick={() => void openCreditPage('westplay')}>
              WestPlay: github.com/enes-less/WestPlay
            </button>
            <button type="button" onClick={() => void openCreditPage('source')}>
              YuTruck source code: github.com/YungYu163/YuTruck
            </button>
          </p>
        </section>

        <section className="cp-about-card" aria-label={cw.brand.reeferTitle}>
          <h3>{cw.brand.reeferTitle}</h3>
          <p>{cw.brand.reeferText}</p>
        </section>

        <section className="cp-about-card cp-about-diagnostics" aria-label={w.diagnostics}>
          <h3>{w.diagnostics}</h3>
          <dl>
            {readings.map((reading) => (
              <div className="cp-about-reading" key={reading.label}>
                <dt>{reading.label}</dt>
                <dd className={reading.mono ? 'cp-about-mono' : undefined}>{reading.value}</dd>
              </div>
            ))}
          </dl>
        </section>
      </div>
    </Panel>
  )
}
