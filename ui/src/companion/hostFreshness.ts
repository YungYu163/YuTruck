/**
 * 主機狀態新鮮度判定（第 7 批收尾，獨立重寫）。
 * 主機約每秒送一次狀態；沉默逾十秒視為無回應，
 * 首次狀態到達前給十五秒啟動寬限。睡眠喚醒可能短暫觸發，
 * 下一次狀態到達即自動回復。
 */
export type HostFreshness = 'fresh' | 'never' | 'stale'

const STALE_AFTER_MS = 10_000
const STARTUP_GRACE_MS = 15_000

export function hostFreshness(ageMs: number | null, sinceStartMs: number): HostFreshness {
  if (ageMs === null) return sinceStartMs > STARTUP_GRACE_MS ? 'stale' : 'never'
  return ageMs > STALE_AFTER_MS ? 'stale' : 'fresh'
}
