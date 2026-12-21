import { describe, expect, it } from 'vitest'
import { poweredOff, withGame } from './withGame'

describe('withGame 隨遊戲暫停與續播', () => {
  it('離開遊戲時暫停正在播的影片；沒在播就不介入', () => {
    expect(withGame(true, false, true, false, true)).toBe('pause')
    expect(withGame(true, false, false, false, true)).toBe(null)
  })

  it('回到遊戲只續播被系統暫停的，玩家自己暫停的不自動播回', () => {
    expect(withGame(false, true, false, true, true)).toBe('play')
    expect(withGame(false, true, false, false, true)).toBe(null)
  })

  it('車輛斷電時不續播，但離開遊戲照常暫停', () => {
    expect(withGame(false, true, false, true, false)).toBe(null)
    expect(withGame(true, false, true, false, false)).toBe('pause')
  })

  it('狀態沒有變化時不做任何事', () => {
    expect(withGame(true, true, true, true, true)).toBe(null)
    expect(withGame(false, false, true, false, true)).toBe(null)
  })
})

describe('poweredOff 車輛斷電時刻', () => {
  it('只在由開轉關的那一刻成立', () => {
    expect(poweredOff(false, true)).toBe(true)
    expect(poweredOff(true, true)).toBe(false)
    expect(poweredOff(true, false)).toBe(false)
  })
})
