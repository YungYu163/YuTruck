import { useEffect, useState } from 'react'
import { appVersion } from '../bridge'
import { BRAND } from '../brand'
import { diagnosticReport, downloadDiagnosticReport } from '../diagnostics'
import { Button, Group, Panel, Row } from '../room/parts'
import { banner } from '../room/room'
import { GLOW, useScreenAt } from '../room/screen'
import { appLogPlace, hostStatusAgeMs } from '../useHostStatus'
import { type PageProps, screenState } from './page'

/** How long the screen says the report was copied. */
const COPIED_MS = 3200

/**
 * YestPlay itself: its fork version and attribution, and the live details of YestPlay and the game for when something isn't
 * right, with a report of them to copy for whoever helps, and where the logs are (app.log in the retained WestPlay-compatible data folder where Documents refused it). On the room's screen, the Dashboard; a banner says when the report's
 * copied.
 */
export function About({ status, setup, settings, cw }: PageProps) {
  const w = cw.about
  const [version, setVersion] = useState('')
  const [copied, setCopied] = useState(false)
  // Where this run's app.log is; null if it couldn't be made anywhere.
  const [appLog, setAppLog] = useState<string | null>(null)
  useEffect(() => {
    appVersion().then(setVersion, () => setVersion(BRAND.version))
    appLogPlace().then(setAppLog, () => setAppLog(null))
  }, [])
  useEffect(() => {
    if (!copied) return
    const timer = window.setTimeout(() => setCopied(false), COPIED_MS)
    return () => window.clearTimeout(timer)
  }, [copied])
  useScreenAt('dashboard', GLOW.dashboard, copied ? banner(w.copied) : null)

  const copy = () => {
    const text = diagnosticReport({
      version: version || BRAND.version,
      state: screenState(status),
      status,
      games: setup.games,
      settings: settings.settings,
      appLog,
      userAgent: navigator.userAgent,
      hostStatusAgeMs: hostStatusAgeMs(),
    })
    // Clipboard refused (WebView permission/focus): save the same report as a file instead of losing it.
    Promise.resolve()
      .then(() => navigator.clipboard.writeText(text))
      .then(
        () => setCopied(true),
        () => downloadDiagnosticReport(text),
      )
  }

  return (
    <Panel
      place="page"
      title={w.title}
      sub={w.sub}
      action={
        <Button glass onClick={copy}>
          {w.copy}
        </Button>
      }
    >
      <Group place={4}>
        <Row title={`${BRAND.name} ${BRAND.byline}`} detail={cw.brand.tagline} value={version || BRAND.version} />
        <Row title={cw.brand.edition} detail={cw.brand.fork} value="GPL-3.0-or-later" />
        <Row title={cw.brand.reeferTitle} detail={cw.brand.reeferText} />
      </Group>
      <Group title={w.diagnostics} place={5}>
        <Row
          title={w.frames}
          value={status?.screenDrawing ? w.perSecond.replace('{n}', String(status.framesPerSecond)) : '—'}
        />
        <Row title={w.dropped} value={status ? String(status.droppedTotal) : '—'} />
        <Row title={w.cabGpu} detail={status?.cabAdapter ?? '—'} />
        <Row title={w.gameGpu} detail={status?.gameAdapter ?? w.waitingForGame} />
        <Row title={w.webview} value={status?.webviewVersion || '—'} />
        <Row title={w.log} detail="Documents\WestPlay\logs\plugin.log" />
        <Row title={w.appLog} detail={appLog ?? '—'} />
      </Group>
    </Panel>
  )
}
