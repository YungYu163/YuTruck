// Reefer control app (original addition, GPL-3.0-or-later like the rest of this tree).
// Reads Zasty Reefer's local API and sends its commands, so the reefer is controlled
// natively on the truck's centre screen instead of through the Safari app.
import { useEffect, useState } from 'react'
import './reefer.css'

interface ReeferStatus {
  box: number
  setpoint: number
  ambient: number
  cargo?: string
  state: string
  alarm?: boolean
}

const BASE = 'http://localhost:25560'
const STATES: Record<string, string> = {
  off: '關閉', stopped: '已停機', starting: '啟動中',
  defrost: '除霜中', high: '高速運行', low: '低速運行',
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
  const poll = async () => {
    try {
      const r = await fetch(`${BASE}/status`)
      const d = await r.json()
      setStatus(d.reefer ?? null)
    } catch {
      setStatus(null)
    }
  }
  useEffect(() => {
    void poll()
    const id = setInterval(() => void poll(), 2000)
    return () => clearInterval(id)
  }, [])
  const cmd = async (c: string) => {
    try { await fetch(`${BASE}/cmd/${c}`) } catch { /* poll shows connection state */ }
    void poll()
  }
  const state = status
    ? (STATES[status.state] ?? status.state) + (status.alarm ? ' ⚠ 警報' : '')
    : '未連接 Zasty'
  const details = status
    ? `設定 ${status.setpoint}°C · 環境 ${status.ambient.toFixed(1)}°C · 貨物 ${status.cargo || '未裝貨'}`
    : '設定 -- · 環境 -- · 貨物 未裝貨'
  return (
    <section className="app-panel reefer-app" aria-label="冷藏">
      <div className="reefer-main">
        <h2>冷藏機組</h2>
        <div className="reefer-temp">{status ? `${status.box.toFixed(1)}°` : '--°'}</div>
        <div className="reefer-state">{state} · {details}</div>
      </div>
      <div className="reefer-dock">
        {COMMANDS.map(([c, label, kind]) => (
          <button key={c} type="button" data-kind={kind || undefined} onClick={() => void cmd(c)}>
            <span>{label}</span>
          </button>
        ))}
      </div>
    </section>
  )
}
