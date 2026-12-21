import { describe, expect, it } from 'vitest'
import { readKept } from './kept'

// 虛構的冷鏈主題播放清單，作快取讀回的樣本。
const sample = {
  uri: 'spotify:playlist:precoolnightrun0000001',
  kind: 'playlist',
  name: 'Pre-Cool Night Run',
  by: 'Cold Chain Radio',
  description: '',
  image: 'https://i.scdn.co/image/coldchaincover00000001',
  color: '#123a4a',
}

describe('readKept', () => {
  it('首頁與音樂庫按存入的樣子讀回', () => {
    const kept = readKept(
      JSON.stringify({
        shortcuts: [sample],
        recent: { title: 'Recently played', items: [sample] },
        library: [sample],
      }),
    )
    expect(kept.shortcuts).toHaveLength(1)
    expect(kept.recent?.title).toBe('Recently played')
    expect(kept.library?.[0].image).toBe('https://i.scdn.co/image/coldchaincover00000001')
  })

  it('封面只接受 Spotify 圖床，項目本身不合格的整項丟棄', () => {
    const kept = readKept(
      JSON.stringify({
        shortcuts: [
          { ...sample, image: 'https://evil.example/x.png' },
          { ...sample, uri: 'javascript:x' },
          { name: 'x' },
        ],
        library: null,
      }),
    )
    expect(kept.shortcuts).toHaveLength(1)
    expect(kept.shortcuts[0].image).toBeNull()
    expect(kept.library).toBeNull()
  })

  it('其他任何內容一律當作沒有快取', () => {
    expect(readKept('not json').shortcuts).toEqual([])
    expect(readKept(null).recent).toBeNull()
  })
})
