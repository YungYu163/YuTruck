// Reefer control app (original addition, GPL-3.0-or-later like the rest of this tree).
// Reads Zasty Reefer's local API and sends its commands, so the reefer is controlled
// natively on the truck's centre screen instead of through the Safari app.
import { useEffect, useRef, useState } from 'react'
import { fetchWithTimeout, nextPollDelay, parseReeferStatus, type ReeferStatus } from './reeferStatus'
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
const COMMANDS: ReadonlyArray<readonly [string, string, string]> = [
  ['reefer_sp_down', '− 降溫', 'temp'],
  ['reefer_power', '電源', 'power'],
  ['reefer_sp_up', '+ 升溫', 'temp'],
  ['reefer_mode', '模式', ''],
  ['reefer_defrost', '除霜', ''],
  ['reefer_precool', '預冷', ''],
]

export function ReeferApp() {
  const [status, setStatus] = useState<ReeferStatus | null>(null)
  const [busy, setBusy] = useState<string | null>(null)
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
  return (
    <section className="app-panel reefer-app" aria-label="冷藏">
      <div className="reefer-main">
        <h2>冷藏機組</h2>
        <div className="reefer-temp">{status ? `${status.box.toFixed(1)}°` : '--°'}</div>
        <div className="reefer-state">
          {state} · {details}
        </div>
      </div>
      <div className="reefer-dock">
        {COMMANDS.map(([c, label, kind]) => (
          <button
            key={c}
            type="button"
            disabled={busy !== null}
            data-kind={kind || undefined}
            onClick={() => void cmd(c)}
          >
            <span>{label}</span>
          </button>
        ))}
      </div>
    </section>
  )
}
