/** Idle time, in milliseconds, before the dashboard map takes over the whole panel. */
export const UNTOUCHED_MS = 30_000

/** Road speed, in km/h, from which that takeover is allowed at all. */
export const GROWS_FROM_KMH = 30

/**
 * Decide whether the map may expand right now. Three things must line up: the
 * feature is enabled (and there are widgets to displace), the truck is moving
 * at least {@link GROWS_FROM_KMH} in either direction, and nobody has touched
 * the screen for at least {@link UNTOUCHED_MS}.
 */
export function mapGrows(on: boolean, kmh: number, untouchedMs: number): boolean {
  if (!on) return false
  const movingFastEnough = Math.abs(kmh) >= GROWS_FROM_KMH
  const leftAloneLongEnough = untouchedMs >= UNTOUCHED_MS
  return movingFastEnough && leftAloneLongEnough
}
