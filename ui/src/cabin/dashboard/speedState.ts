/**
 * Overspeed warning state for one frame, with a one-unit dead band.
 *
 * The warning switches on only once the shown speed passes the limit, and
 * switches off only once it falls a whole unit below the limit, so sitting
 * exactly on the boundary does not make the readout flicker. Readings that
 * are not finite, or a missing/non-positive limit, never warn.
 */
export function nextOverSpeed(wasOver: boolean, speed: number, limit: number): boolean {
  const usable = Number.isFinite(speed) && Number.isFinite(limit) && limit > 0
  if (!usable) return false
  const threshold = wasOver ? limit - 1 : limit
  return speed > threshold
}
