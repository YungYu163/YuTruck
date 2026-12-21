import { describe, expect, it } from 'vitest'
import { type NowPlayingSource, shownSource } from './nowPlaying'

const allOff: Record<NowPlayingSource, boolean> = {
  video: false,
  spotify: false,
  appleMusic: false,
  youtubeMusic: false,
}

function flags(...on: NowPlayingSource[]): Record<NowPlayingSource, boolean> {
  const result = { ...allOff }
  for (const source of on) result[source] = true
  return result
}

describe('shownSource', () => {
  it('prefers whatever is playing, video winning a tie', () => {
    expect(shownSource(flags('appleMusic'), flags('video', 'appleMusic'), null)).toBe('appleMusic')
    expect(shownSource(flags('video', 'appleMusic'), flags('video', 'appleMusic'), null)).toBe('video')
  })

  it('keeps the last song through the gap before the next one', () => {
    // Nothing playing for a moment, a paused video waiting underneath.
    expect(shownSource(allOff, flags('video', 'appleMusic'), 'appleMusic')).toBe('appleMusic')
  })

  it('keeps the last source while paused, until it empties', () => {
    expect(shownSource(allOff, flags('video', 'spotify'), 'spotify')).toBe('spotify')
    // Signed out / emptied: fall back to the first source with content.
    expect(shownSource(allOff, flags('video'), 'spotify')).toBe('video')
  })

  it('falls back to the first loaded source, then to nothing', () => {
    expect(shownSource(allOff, flags('appleMusic', 'youtubeMusic'), null)).toBe('appleMusic')
    expect(shownSource(allOff, allOff, null)).toBeNull()
    expect(shownSource(allOff, allOff, 'spotify')).toBeNull()
  })
})
