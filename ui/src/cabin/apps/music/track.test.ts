import { describe, expect, it } from 'vitest'
import type { MediaSource } from '../../../shared/media'
import { readyToShow, trackKey } from './track'

/** 一首虛構的冷鏈公路歌，作為測試用的媒體來源。 */
function reeferSong(overrides: Partial<MediaSource> = {}): MediaSource {
  return {
    id: 'AppleMusic.exe',
    service: 'appleMusic',
    title: '零下二十五度',
    artist: '霜線公路樂團',
    album: '冷藏車廂日誌',
    artwork: 'cover-key',
    status: 'playing',
    positionMs: 0,
    positionAt: 0,
    durationMs: 240_000,
    controls: { playPause: true, next: true, previous: true, shuffle: false, repeat: false },
    shuffle: null,
    repeat: null,
    ...overrides,
  }
}

describe('trackKey 歌曲身分鍵', () => {
  it('分得清不同歌曲，但不受播放進度影響', () => {
    // 同一首歌播到一半又暫停，身分不變。
    expect(trackKey(reeferSong())).toBe(trackKey(reeferSong({ positionMs: 90_000, status: 'paused' })))
    // 歌名不同，是另一首。
    expect(trackKey(reeferSong())).not.toBe(trackKey(reeferSong({ title: '預冷完成' })))
    // 同一首歌改由另一個程式播放，也當切歌處理。
    expect(trackKey(reeferSong())).not.toBe(trackKey(reeferSong({ id: 'Spotify.exe' })))
  })
})

describe('readyToShow 換場時機', () => {
  it('封面未到先等；無封面或等候逾時則直接換', () => {
    expect(readyToShow(reeferSong(), null, false)).toBe(false)
    expect(readyToShow(reeferSong(), 'data:image/jpeg;base64,x', false)).toBe(true)
    expect(readyToShow(reeferSong({ artwork: null }), null, false)).toBe(true)
    expect(readyToShow(reeferSong(), null, true)).toBe(true)
  })
})
