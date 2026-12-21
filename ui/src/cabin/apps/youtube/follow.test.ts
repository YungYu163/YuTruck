import { describe, expect, it } from 'vitest'
import { follow, LOAD_MS } from './follow'

describe('follow 跟隨主機回報', () => {
  it('頁面重載後，還原主機正在播的影片', () => {
    expect(follow(null, 'abc', null, 0)).toEqual({ shown: 'restore', loading: null })
    expect(follow('abc', 'abc', null, 0)).toEqual({ shown: 'keep', loading: null })
  })

  it('點播等待期內保留畫面，直到主機播到該支或等待逾時', () => {
    const loading = { video: 'new', at: 1000 }
    expect(follow('new', 'old', loading, 2000)).toEqual({ shown: 'keep', loading })
    expect(follow('new', 'new', loading, 3000)).toEqual({ shown: 'keep', loading: null })
    expect(follow('new', 'old', loading, 1000 + LOAD_MS)).toEqual({ shown: 'restore', loading: null })
  })

  it('主機未運行時清除顯示，除非有點播正在途中', () => {
    expect(follow('abc', null, null, 0)).toEqual({ shown: 'clear', loading: null })
    expect(follow(null, null, null, 0)).toEqual({ shown: 'keep', loading: null })
    const loading = { video: 'abc', at: 0 }
    expect(follow('abc', null, loading, 500)).toEqual({ shown: 'keep', loading })
  })
})
