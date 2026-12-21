import { describe, expect, it } from 'vitest'
import type { Playback } from './appleMusic'
import { positionOf } from './time'

/** 一段正在播放的狀態：錨點在時鐘 20 秒處、進度 42.5 秒、全長 180 秒。 */
function playingAt(change: Partial<Playback> = {}): Playback {
  return {
    context: null,
    tracks: [],
    index: 0,
    playing: true,
    loading: false,
    position: 42.5,
    at: 20_000,
    duration: 180,
    preview: false,
    shuffle: false,
    repeat: 'off',
    volume: 1,
    direction: 1,
    ...change,
  }
}

describe('歌曲進度的推算', () => {
  it('播放中，進度隨時鐘往前走', () => {
    // 錨點後 2.5 秒，進度應由 42.5 秒推進到 45 秒。
    expect(positionOf(playingAt(), 22_500)).toBeCloseTo(45)
  })

  it('畫面時鐘比錨點舊時，進度不倒退', () => {
    // 暫停後恢復播放：錨點已更新，但進度條的時鐘還停在暫停之前，
    // 此刻應顯示錨點進度本身，而不是往回減。
    expect(positionOf(playingAt(), 15_000)).toBe(42.5)
  })

  it('暫停或等聲音跟上時，進度凍結', () => {
    expect(positionOf(playingAt({ playing: false }), 60_000)).toBe(42.5)
    expect(positionOf(playingAt({ loading: true }), 60_000)).toBe(42.5)
  })
})
