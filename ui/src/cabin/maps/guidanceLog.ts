import { postToHost } from '../../shared/host'
import { useLive } from '../state/store'
import { guidanceLine } from './guidance'

// 定期把駕駛室當前的導航指引寫進主機日誌，方便事後追查顯示問題。

/** 有路線時，每隔多久記錄一次導航指引。 */
const LOG_INTERVAL_MS = 30_000

/** 取當前導航指引一行並送交主機；沒有路線或無指引時不送。 */
function sendGuidanceLine(): void {
  const { route, routeNext, telemetry } = useLive.getState()
  if (!route) return
  const line = guidanceLine(route, routeNext, telemetry?.navigationDistance ?? 0)
  if (line) postToHost({ type: 'guidance', line })
}

/** 啟動定期記錄，回傳停止函式。 */
export function logGuidance(): () => void {
  const timer = window.setInterval(sendGuidanceLine, LOG_INTERVAL_MS)
  return () => window.clearInterval(timer)
}
