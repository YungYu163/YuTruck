// Reefer control app (original addition, GPL-3.0-or-later like the rest of this tree).
// Reads Zasty Reefer's local API and sends its commands, so the reefer is controlled
// natively on the truck's centre screen instead of through the Safari app.
import { useEffect, useRef, useState } from 'react'
import { fetchWithTimeout, nextPollDelay, parseReeferStatus, type ReeferStatus } from './reeferStatus'
import { useLive } from '../../state/store'
import { MANUAL_OPTIONS, activeRequirement, fmtTarget, jobKey, manualLabel, requirementForCategory } from './reeferJob'
import {
  ReeferJobStrip, markPrecoolPressed, precoolPressedFor, setManualCargo, useManualCargo,
} from './ReeferJobPrompt'
import './reefer.css'

const BASE = 'http://localhost:25560'
const STATES: Record<string, string> = {
  off: '關閉',
  stopped: '已停機',
  starting: '啟動中',
  defrost: '除霜中',
  high: '高速運行',
  low: '低速運行',
}
type CommandIcon = 'power' | 'mode' | 'defrost' | 'precool' | null
const COMMANDS: ReadonlyArray<readonly [string, string, string, CommandIcon]> = [
  ['reefer_sp_down', '− 降溫', 'temp', null],
  ['reefer_power', '電源', 'power', 'power'],
  ['reefer_sp_up', '+ 升溫', 'temp', null],
  ['reefer_mode', '模式', '', 'mode'],
  ['reefer_defrost', '除霜', '', 'defrost'],
  ['reefer_precool', '預冷', '', 'precool'],
]

/** Line icons for the dock buttons, drawn inline so no asset files are needed. */
function DockIcon({ icon }: { icon: CommandIcon }) {
  if (!icon) return null
  const common = {
    className: 'reefer-btn-icon',
    viewBox: '0 0 24 24',
    fill: 'none',
    stroke: 'currentColor',
    strokeWidth: 2,
    strokeLinecap: 'round' as const,
    strokeLinejoin: 'round' as const,
    'aria-hidden': true,
  }
  switch (icon) {
    case 'power':
      return (
        <svg {...common}>
          <path d="M12 3v8" />
          <path d="M6.3 6.5a8 8 0 1 0 11.4 0" />
        </svg>
      )
    case 'mode':
      return (
        <svg {...common}>
          <path d="M4 7h9M17 7h3M4 12h3M11 12h9M4 17h11M19 17h1" />
          <circle cx="15" cy="7" r="2" />
          <circle cx="9" cy="12" r="2" />
          <circle cx="17" cy="17" r="2" />
        </svg>
      )
    case 'defrost':
      return (
        <svg {...common}>
          <path d="M7 15a4.5 4.5 0 1 1 .8-8.9A5.5 5.5 0 0 1 18.5 8 3.8 3.8 0 0 1 17.5 15Z" />
          <path d="M8.5 18l-.7 2M12.5 18l-.7 2M16.5 18l-.7 2" />
        </svg>
      )
    case 'precool':
      return (
        <svg {...common}>
          <path d="M12 3v18M4.2 7.5l15.6 9M19.8 7.5l-15.6 9" />
          <path d="M12 6.5 9.8 4.3M12 6.5l2.2-2.2M12 17.5l-2.2 2.2M12 17.5l2.2 2.2" />
        </svg>
      )
  }
}

export function ReeferApp() {
  const [status, setStatus] = useState<ReeferStatus | null>(null)
  const [busy, setBusy] = useState<string | null>(null)
  const [precoolTick, setPrecoolTick] = useState(0)
  const [selecting, setSelecting] = useState(false)
  const job = useLive((state) => state.job)
  const manual = useManualCargo()
  const active = activeRequirement(job, manual)
  const req = active?.req ?? null
  const isManual = active?.source === 'manual'
  const guideKey = isManual ? `manual:${manual}` : job && req ? jobKey(job) : ''
  // An accepted job replaces the manual selection for good.
  useEffect(() => {
    if (active?.source === 'job' && manual) setManualCargo(null)
  }, [active?.source, manual])
  const polling = useRef(false)
  const pollAgain = useRef(false)
  const busyRef = useRef<string | null>(null)
  // Bumped on every mount/unmount: a poll loop from a previous mount (React StrictMode remounts in
  // development, which is how this is tested) must not keep running beside the new one.
  const generation = useRef(0)
  const failures = useRef(0)
  const poll = async (gen: number): Promise<boolean> => {
    if (polling.current) {
      // A command finishing mid-poll still needs a fresh read after it, not the in-flight one.
      pollAgain.current = true
      return false
    }
    polling.current = true
    try {
      const r = await fetchWithTimeout(`${BASE}/status`)
      const next = r.ok ? parseReeferStatus(await r.json()) : null
      if (generation.current === gen) setStatus(next)
      failures.current = next ? 0 : failures.current + 1
      return next !== null
    } catch {
      if (generation.current === gen) setStatus(null)
      failures.current += 1
      return false
    } finally {
      polling.current = false
      if (pollAgain.current) {
        pollAgain.current = false
        if (generation.current === gen) void poll(gen)
      }
    }
  }
  useEffect(() => {
    const gen = ++generation.current
    let timer: ReturnType<typeof setTimeout> | null = null
    const again = async () => {
      const ok = await poll(gen)
      if (generation.current !== gen) return
      timer = setTimeout(() => void again(), nextPollDelay(ok, failures.current))
    }
    void again()
    return () => {
      generation.current += 1
      if (timer !== null) clearTimeout(timer)
    }
    // poll is stable in effect through refs; mount once.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])
  const cmd = async (c: string) => {
    // Guarded by ref as well as state: two taps in the same frame must not toggle power twice.
    if (busyRef.current !== null) return
    if (c === 'reefer_precool' && guideKey) {
      markPrecoolPressed(guideKey)
      setPrecoolTick((n) => n + 1)
    }
    busyRef.current = c
    setBusy(c)
    const gen = generation.current
    try {
      const r = await fetchWithTimeout(`${BASE}/cmd/${c}`)
      // An HTTP error is a failed command, not a success: mark offline at once.
      if (!r.ok) throw new Error(String(r.status))
    } catch {
      failures.current += 1
      if (generation.current === gen) setStatus(null)
    }
    busyRef.current = null
    if (generation.current === gen) {
      setBusy(null)
      void poll(gen)
    }
  }
  const state = status ? (STATES[status.state] ?? status.state) + (status.alarm ? ' ⚠ 警報' : '') : '未連接 Zasty'
  const details = status
    ? `設定 ${status.setpoint}°C · 環境 ${status.ambient.toFixed(1)}°C · 貨物 ${status.cargo || '未裝貨'}`
    : '設定 -- · 環境 -- · 貨物 未裝貨'
  const choose = (category: (typeof MANUAL_OPTIONS)[number]['category']) => {
    setManualCargo(category)
    setSelecting(false)
  }
  return (
    <section className="app-panel reefer-app has-job-card" aria-label="冷藏">
      <div className="reefer-main">
        <h2>冷藏機組</h2>
        <div className="reefer-temp">{status ? `${status.box.toFixed(1)}°` : '--°'}</div>
        <div className="reefer-state">
          {state} · {details}
        </div>
      </div>
      {selecting ? (
        <div className="reefer-manual-picker" aria-label="選擇貨物預冷">
          <div className="reefer-manual-title">選擇貨物預冷</div>
          <div className="reefer-manual-grid">
            {MANUAL_OPTIONS.map((option) => {
              const optionReq = requirementForCategory(option.category)
              return (
                <button key={option.category} type="button" onClick={() => choose(option.category)}>
                  <span>{option.label}</span>
                  <strong>{optionReq ? fmtTarget(optionReq.target) : ''}</strong>
                </button>
              )
            })}
          </div>
          <button type="button" className="reefer-manual-cancel" onClick={() => setSelecting(false)}>
            取消
          </button>
        </div>
      ) : (
        <>
          {active && req ? (
            <ReeferJobStrip
              key={precoolTick}
              cargo={isManual && manual ? manualLabel(manual) : job?.cargo ?? req.label}
              req={req}
              status={status}
              precoolPressed={precoolPressedFor(guideKey)}
              loaded={!isManual && Boolean(job?.cargoLoaded)}
              actions={isManual ? (
                <span className="reefer-strip-actions">
                  <button type="button" onClick={() => setSelecting(true)}>更換</button>
                  <button type="button" onClick={() => setManualCargo(null)}>取消</button>
                </span>
              ) : undefined}
            />
          ) : (
            <button type="button" className="reefer-manual-open" onClick={() => setSelecting(true)}>
              選擇貨物預冷
            </button>
          )}
          <div className="reefer-dock">
            {COMMANDS.map(([c, label, kind, icon]) => (
              <button
                key={c}
                type="button"
                disabled={busy !== null}
                data-kind={kind || undefined}
                aria-label={label}
                onClick={() => void cmd(c)}
              >
                <DockIcon icon={icon} />
                {icon !== 'power' && <span>{label}</span>}
              </button>
            ))}
          </div>
        </>
      )}
    </section>
  )
}
