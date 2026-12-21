import { useEffect, useState } from 'react'
import { useLive } from '../state/store'
import { GROWS_FROM_KMH, mapGrows, UNTOUCHED_MS } from './mapGrows'

/**
 * Input that counts as the driver using the screen: pointer movement (which
 * only happens while the interaction key is held), a press, the wheel, or a
 * key press.
 */
const ACTIVITY_EVENTS = ['pointermove', 'pointerdown', 'wheel', 'keydown'] as const

/**
 * Page-clock timestamp of the most recent activity. Loading the page counts
 * as activity, so the map cannot grow the instant the dashboard appears.
 * Tracked at module level because the screen can be touched while no
 * dashboard is mounted, and that touch must still reset the idle timer.
 */
let lastActivityAt = performance.now()

type ActivityListener = () => void
const activityListeners = new Set<ActivityListener>()

function noteActivity(): void {
  lastActivityAt = performance.now()
  for (const listener of activityListeners) listener()
}

if (typeof window !== 'undefined') {
  for (const eventName of ACTIVITY_EVENTS) {
    window.addEventListener(eventName, noteActivity, { passive: true, capture: true })
  }
}

/**
 * Whether the dashboard map should currently be expanded to fill the panel.
 *
 * Expansion requires the feature to be switched on, the truck to be moving
 * at {@link GROWS_FROM_KMH} or faster, and the screen to have been left
 * alone for {@link UNTOUCHED_MS}. Touching the screen or slowing down
 * shrinks the map back and brings the widgets with it.
 */
export function useMapGrown(on: boolean): boolean {
  const fastEnough = useLive((state) => Math.abs(state.telemetry?.speed ?? 0) * 3.6 >= GROWS_FROM_KMH)
  const [idleLongEnough, setIdleLongEnough] = useState(false)

  useEffect(() => {
    if (!on || !fastEnough) {
      setIdleLongEnough(false)
      return
    }
    let wakeUp: ReturnType<typeof setTimeout> | undefined
    const reevaluate = () => {
      clearTimeout(wakeUp)
      const untouchedMs = performance.now() - lastActivityAt
      // Speed and the on/off switch are already known-good in this branch,
      // so the shared predicate is asked only about the idle duration.
      setIdleLongEnough(mapGrows(true, GROWS_FROM_KMH, untouchedMs))
      if (untouchedMs < UNTOUCHED_MS) {
        wakeUp = setTimeout(reevaluate, UNTOUCHED_MS - untouchedMs)
      }
    }
    reevaluate()
    activityListeners.add(reevaluate)
    return () => {
      clearTimeout(wakeUp)
      activityListeners.delete(reevaluate)
    }
  }, [on, fastEnough])

  return on && fastEnough && idleLongEnough
}
