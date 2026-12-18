// Cold-chain guidance strip inside the reefer app (GPL-3.0-or-later): cargo
// and target, the single next manual action, four progress dots. No top HUD
// (Yu found it redundant), no checklist, no one-tap precool: the driver
// presses power, precool and the temperature buttons themselves.
import { useEffect, useState } from 'react'
import type { ReeferStatus } from './reeferStatus'
import {
  fmtTarget, isBoxReady, reeferHud,
  type ReeferCategory, type ReeferRequirement,
} from './reeferJob'
import './reefer.css'

const seen = (key: string) => {
  try { return localStorage.getItem(key) === '1' } catch { return false }
}
const mark = (key: string) => {
  try { localStorage.setItem(key, '1') } catch { /* private mode: HUD may repeat, never crash */ }
}

/** Whether the player has pressed precool for this job (remembered across screens). */
export function precoolPressedFor(key: string): boolean {
  return seen(`yestplay-reefer-precool:${key}`)
}
export function markPrecoolPressed(key: string): void {
  mark(`yestplay-reefer-precool:${key}`)
}

/** Manual cargo selection (freight market: GPS alone creates no job). */
const MANUAL_KEY = 'yestplay-reefer-manual-cargo'
const MANUAL_EVENT = 'yestplay-reefer-manual-changed'
export function manualCargo(): ReeferCategory | null {
  try { return (localStorage.getItem(MANUAL_KEY) as ReeferCategory | null) || null } catch { return null }
}
export function setManualCargo(category: ReeferCategory | null): void {
  try {
    if (category) localStorage.setItem(MANUAL_KEY, category)
    else localStorage.removeItem(MANUAL_KEY)
  } catch { /* private mode */ }
  window.dispatchEvent(new Event(MANUAL_EVENT))
}
export function useManualCargo(): ReeferCategory | null {
  const [category, setCategory] = useState<ReeferCategory | null>(() => manualCargo())
  useEffect(() => {
    const sync = () => setCategory(manualCargo())
    window.addEventListener(MANUAL_EVENT, sync)
    window.addEventListener('storage', sync)
    return () => { window.removeEventListener(MANUAL_EVENT, sync); window.removeEventListener('storage', sync) }
  }, [])
  return category
}

/** Four small dots: power, precool, setpoint, box ready. */
function Dots({ done }: { done: number }) {
  return (
    <span className="reefer-hud-dots" aria-label={`進度 ${done}/4`}>
      {[0, 1, 2, 3].map((i) => (
        <span key={i} className={i < done ? 'is-done' : i === done ? 'is-current' : ''} />
      ))}
    </span>
  )
}

/**
 * The slim job strip inside the reefer app: cargo and target on the left,
 * the one next action in amber, progress dots on the right. Nothing else.
 */
export function ReeferJobStrip({
  cargo, req, status, precoolPressed = false, loaded = false, actions,
}: {
  cargo: string
  req: ReeferRequirement
  status: ReeferStatus | null
  precoolPressed?: boolean
  loaded?: boolean
  actions?: React.ReactNode
}) {
  const hud = reeferHud(req, status, precoolPressed)
  const loadedText = !status
    ? '已裝載'
    : isBoxReady(status.box, req)
      ? `完美溫度，已裝載 · 箱溫 ${status.box.toFixed(1)}°C`
      : status.box > req.target
        ? `箱溫偏高，已裝載 · ${status.box.toFixed(1)}°C`
        : `箱溫偏低，已裝載 · ${status.box.toFixed(1)}°C`
  return (
    <div className={`reefer-job-strip${hud.ready || loaded ? ' is-ready' : ''}`} role="status">
      <strong>{cargo} · 預冷到 {fmtTarget(req.target)}</strong>
      <span className="reefer-hud-instruction">
        {loaded ? loadedText : hud.instruction}
      </span>
      <Dots done={loaded ? 4 : hud.done} />
      {actions}
    </div>
  )
}

