/**
 * YestPlay 地圖準備 ETA（companion 重寫，第 4 批地圖組）。
 * 由最近的進度樣本估算尚餘秒數；證據不足時回 null，不亂報。
 */
export interface ProgressSample {
  at: number
  progress: number
}

const STALL_MS = 30_000
const MIN_SPAN_MS = 10_000
const MIN_GAIN = 0.01

export function estimateSecondsLeft(samples: readonly ProgressSample[], now?: number): number | null {
  if (samples.length < 2) return null
  const last = samples[samples.length - 1]
  // 半分鐘無新樣本＝進度停滯，舊估算作廢，不繼續許諾。
  if (now !== undefined && now - last.at > STALL_MS) return null
  // 只用最後一段單調上升的樣本：重啟（進度倒退）之前的全部丟棄。
  let first = last
  for (let i = samples.length - 2; i >= 0; i -= 1) {
    if (samples[i].progress > samples[i + 1].progress) break
    first = samples[i]
  }
  const spanSeconds = (last.at - first.at) / 1000
  const gained = last.progress - first.progress
  if (spanSeconds * 1000 < MIN_SPAN_MS || gained < MIN_GAIN || last.progress >= 1) return null
  const eta = ((1 - last.progress) / gained) * spanSeconds
  return Number.isFinite(eta) ? Math.round(eta) : null
}

/** 語言中立的緊湊 ETA 標籤（`~45 s`、`~3 min`、`~1 h 5 min`）。 */
export function etaLabel(seconds: number | null): string | null {
  if (seconds === null || !Number.isFinite(seconds) || seconds < 0) return null
  if (seconds < 90) return `~${Math.max(5, Math.round(seconds / 5) * 5)} s`
  const minutes = Math.ceil(seconds / 60)
  if (minutes < 90) return `~${minutes} min`
  return `~${Math.floor(minutes / 60)} h ${minutes % 60} min`
}
