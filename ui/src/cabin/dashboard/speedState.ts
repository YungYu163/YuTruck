/**
 * Overspeed with hysteresis, on the displayed (rounded) numbers: turns red above the limit, and only
 * clears once a full unit under it, so hovering at the boundary does not flicker every frame.
 */
export function nextOverSpeed(wasOver: boolean, speed: number, limit: number): boolean {
  if (!Number.isFinite(speed) || !Number.isFinite(limit) || limit <= 0) return false
  return wasOver ? speed > limit - 1 : speed > limit
}
