/** Whether host status is fresh, not yet arrived, or stale (host thread wedged or gone silent). */
export type HostFreshness = 'fresh' | 'never' | 'stale'

/**
 * The host sends status about once a second. Ten seconds of silence is stale; before the first status,
 * fifteen seconds is allowed for startup. Sleep/wake can trip this briefly, and the next status clears it.
 */
export function hostFreshness(ageMs: number | null, sinceStartMs: number): HostFreshness {
  if (ageMs === null) return sinceStartMs > 15_000 ? 'stale' : 'never'
  return ageMs > 10_000 ? 'stale' : 'fresh'
}
