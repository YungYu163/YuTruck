/**
 * Sources the Now Playing widget can present, in the order they win when
 * several of them are audible at the same time: video first, then the three
 * music players.
 */
export const NOW_PLAYING_ORDER = ['video', 'spotify', 'appleMusic', 'youtubeMusic'] as const

export type NowPlayingSource = (typeof NOW_PLAYING_ORDER)[number]

/**
 * Pick which source Now Playing presents.
 *
 * A source that is actually playing always wins, with ties settled by
 * {@link NOW_PLAYING_ORDER}. When nothing is playing, the source heard most
 * recently keeps the slot for as long as it still has content loaded, which
 * stops a paused video from stealing the widget during the gap between two
 * songs. Failing that, the first source holding anything is shown, and if
 * every source is empty the result is `null` (the widget's idle face).
 */
export function shownSource(
  playing: Record<NowPlayingSource, boolean>,
  has: Record<NowPlayingSource, boolean>,
  last: NowPlayingSource | null,
): NowPlayingSource | null {
  for (const source of NOW_PLAYING_ORDER) {
    if (playing[source]) return source
  }
  if (last !== null && has[last]) return last
  for (const source of NOW_PLAYING_ORDER) {
    if (has[source]) return source
  }
  return null
}
