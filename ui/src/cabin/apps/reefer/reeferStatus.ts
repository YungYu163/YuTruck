// Reefer status parsing and bounded local requests (GPL-3.0-or-later).
export interface ReeferStatus {
  box: number
  setpoint: number
  ambient: number
  cargo?: string
  state: string
  alarm?: boolean
}

const finite = (value: unknown): value is number => typeof value === 'number' && Number.isFinite(value)

/** Accepts only a complete status; malformed local replies must not crash the cab screen. */
export function parseReeferStatus(payload: unknown): ReeferStatus | null {
  if (!payload || typeof payload !== 'object') return null
  const reefer = (payload as { reefer?: unknown }).reefer
  if (!reefer || typeof reefer !== 'object') return null
  const value = reefer as Record<string, unknown>
  if (!finite(value.box) || !finite(value.setpoint) || !finite(value.ambient)) return null
  if (typeof value.state !== 'string' || !value.state) return null
  return {
    box: value.box,
    setpoint: value.setpoint,
    ambient: value.ambient,
    cargo: typeof value.cargo === 'string' ? value.cargo : undefined,
    state: value.state,
    alarm: value.alarm === true,
  }
}

/** Delay before the next poll: live every 2 s; offline backs off to 8 s, so a closed Zasty is not
 * hammered yet recovery is still noticed within ten seconds even if a poll hangs to its timeout. */
export function nextPollDelay(ok: boolean, failures: number): number {
  if (ok) return 2000
  const step = Math.min(Math.max(failures - 1, 0), 2)
  return Math.min(8000, 2000 * 2 ** step)
}

/** A localhost request that cannot hang forever and leave stale temperatures looking live. */
export async function fetchWithTimeout(
  input: string,
  timeoutMs = 1500,
  fetcher: typeof fetch = fetch,
): Promise<Response> {
  const controller = new AbortController()
  const timer = setTimeout(() => controller.abort(), timeoutMs)
  try {
    return await fetcher(input, { signal: controller.signal, cache: 'no-store' })
  } finally {
    clearTimeout(timer)
  }
}
