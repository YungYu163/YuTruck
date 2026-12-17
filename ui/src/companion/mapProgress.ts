import { useEffect, useState } from 'react'
import { estimateSecondsLeft, type ProgressSample } from './mapEta'
import { mapKey, pending as notDone, roundShown } from './mapRound'
import { useGlidingProgress } from './room/room'
import type { HostStatus, MapStatus } from './useHostStatus'

/** A map being made, as the host says. */
export type Building = Extract<MapStatus, { state: 'building' }>

/**
 * The maps being prepared, as the Map page's bar and the sidebar's value show them, worked out once for both
 * (they showed different numbers when each worked out its own, 2026-10-21): the map being made now (the
 * played profile's, else another's, as the maps are made one after another), how far it is (gliding between
 * the builder's words, never far ahead of them), and how far the round is (mapRound.ts: each map an equal
 * share).
 */
export interface MapProgress {
  building: Building | null
  /** Which map is being made: the played profile's (`played`), another's (its `mapKey`), or none. */
  buildingWhich: string | null
  /** A map is being made or waits its turn (for the game to close, or memory, too: as the round counts them). */
  pending: boolean
  /** The played profile's map is ready and none is being made or waits. */
  finished: boolean
  /** The map being made's own progress, as shown (0 to 1). */
  making: number
  /** The round's progress, as shown: the bar's number and the sidebar's. */
  shown: number
  /** Estimated seconds left for the round, once progress has moved enough to estimate (`null`: too early). */
  etaSeconds: number | null
}

/** ETA samples for the round being prepared (module-level: status rerenders the hook every second). */
let etaSamples: ProgressSample[] = []

export function useMapProgress(status: HostStatus | null): MapProgress {
  const map = status?.map ?? { state: 'unknown' as const }
  const others = status?.profileMaps ?? []
  const another = others.find((each) => each.status.state === 'building')
  const building = map.state === 'building' ? map : another?.status.state === 'building' ? another.status : null
  const buildingWhich = map.state === 'building' ? 'played' : another ? mapKey(another) : null
  // As the round has it: a map waiting for the game or for memory isn't done either (counted apart, the bar said
  // finished while one waited: review of 2026-11-11, minor 32).
  const pending = others.some((each) => notDone(each.status))
  const making = useGlidingProgress(building?.done ?? null, building?.stage ?? null, buildingWhich)
  const shown = roundShown(status, making) ?? making
  // ETA samples follow the round as shown (status arrives about once a second). Keep ninety seconds:
  // long enough to smooth stage changes, short enough to follow a faster/slower stretch.
  // Sample the builder's raw round progress, only while a map is actually building: waiting/queued
  // time and the gliding display animation would both distort the rate.
  const rawShown = building ? (roundShown(status, building.done) ?? building.done) : null
  useEffect(() => {
    if (rawShown === null) {
      etaSamples = []
      return
    }
    const now = Date.now()
    const last = etaSamples.at(-1)
    if (last && Math.abs(last.progress - rawShown) < 0.001 && now - last.at < 5000) return
    etaSamples = [...etaSamples.filter((sample) => now - sample.at <= 90_000), { at: now, progress: rawShown }]
  }, [rawShown])
  // A slow tick while building, so a stalled build's ETA expires instead of freezing.
  const [now, setNow] = useState(() => Date.now())
  useEffect(() => {
    if (!building) return
    const timer = window.setInterval(() => setNow(Date.now()), 5000)
    return () => window.clearInterval(timer)
  }, [building])
  return {
    building,
    buildingWhich,
    pending,
    finished: map.state === 'ready' && !pending,
    making,
    shown,
    etaSeconds: building ? estimateSecondsLeft(etaSamples, now) : null,
  }
}
