/** A progress observation: when (ms) and how far (0 to 1). */
export interface ProgressSample {
  at: number
  progress: number
}

/**
 * Estimates seconds left from recent progress. Returns null until there is enough movement to say
 * anything honest: at least ten seconds of samples and one percentage point of progress. A restart
 * (progress going backwards) discards older samples instead of producing a nonsense estimate.
 */
export function estimateSecondsLeft(samples: readonly ProgressSample[], now?: number): number | null {
  if (samples.length < 2) return null
  // Progress that has not moved for half a minute has stalled; an ETA from before the stall would
  // keep promising the same few minutes for as long as it lasts.
  if (now !== undefined && now - samples[samples.length - 1].at > 30_000) return null
  let start = samples.length - 1
  while (start > 0 && samples[start - 1].progress <= samples[start].progress) start -= 1
  const first = samples[start]
  const last = samples[samples.length - 1]
  const elapsed = (last.at - first.at) / 1000
  const gained = last.progress - first.progress
  if (elapsed < 10 || gained < 0.01 || last.progress >= 1) return null
  const eta = ((1 - last.progress) / gained) * elapsed
  return Number.isFinite(eta) ? Math.round(eta) : null
}

/** A compact, language-neutral ETA label for the map banner (`~45 s`, `~3 min`). */
export function etaLabel(seconds: number | null): string | null {
  if (seconds === null || !Number.isFinite(seconds) || seconds < 0) return null
  if (seconds < 90) return `~${Math.max(5, Math.round(seconds / 5) * 5)} s`
  const minutes = Math.ceil(seconds / 60)
  return minutes < 90 ? `~${minutes} min` : `~${Math.floor(minutes / 60)} h ${minutes % 60} min`
}
