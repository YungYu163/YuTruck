import { describe, expect, it } from 'vitest'
import { isReleasedApp, RELEASED_APP_IDS } from './apps'

describe('the apps this release has', () => {
  it('leaves Podcasts for a later release, keeping Home’s order', () => {
    expect(RELEASED_APP_IDS).toEqual(['maps', 'music', 'spotify', 'youtube', 'youtubeMusic', 'reefer', 'settings'])
  })

  it('opens none of the later or removed ones from a saved screen or recent', () => {
    expect(isReleasedApp('podcasts')).toBe(false)
    expect(isReleasedApp('phone')).toBe(false)
    expect(isReleasedApp('messages')).toBe(false)
    expect(isReleasedApp('calendar')).toBe(false)
    expect(isReleasedApp('weather')).toBe(false)
    expect(isReleasedApp('player')).toBe(false)
    expect(isReleasedApp('safari')).toBe(false)
    expect(isReleasedApp('reefer')).toBe(true)
    expect(isReleasedApp('nonsense')).toBe(false)
  })
})
