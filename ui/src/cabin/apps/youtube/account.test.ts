import { describe, expect, it } from 'vitest'
import { keptAccount } from './account'

describe('keptAccount 保存帳戶驗證', () => {
  it('登入中且頭像來自 Google 圖片網域時，完整保留', () => {
    expect(keptAccount({ signedIn: true, avatar: 'https://yt3.ggpht.com/me=s88' })).toEqual({
      signedIn: true,
      avatar: 'https://yt3.ggpht.com/me=s88',
    })
  })

  it('頭像來源不明、或已登出時，頭像一律清除', () => {
    expect(keptAccount({ signedIn: true, avatar: 'https://evil.example/me.png' })).toEqual({
      signedIn: true,
      avatar: null,
    })
    expect(keptAccount({ signedIn: false, avatar: 'https://yt3.ggpht.com/me' })).toEqual({
      signedIn: false,
      avatar: null,
    })
  })

  it('形狀不合的資料不保留', () => {
    expect(keptAccount(null)).toBeNull()
    expect(keptAccount('signed in')).toBeNull()
    expect(keptAccount({ signedIn: 'yes', avatar: null })).toBeNull()
  })
})
