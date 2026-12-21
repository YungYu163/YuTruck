import { describe, expect, it } from 'vitest'
import { ALL_APPS_SHOWN, sortedToggleableApps, toAppShow } from './appShow'

describe('app show toggles', () => {
  it('defaults to all shown', () => {
    expect(toAppShow(undefined)).toEqual(ALL_APPS_SHOWN)
    expect(toAppShow(null)).toEqual(ALL_APPS_SHOWN)
  })
  it('lists shown apps first and hidden ones below, each group in its usual order', () => {
    expect(sortedToggleableApps(undefined)).toEqual(['music', 'spotify', 'youtube', 'youtubeMusic'])
    expect(sortedToggleableApps({ spotify: false })).toEqual(['music', 'youtube', 'youtubeMusic', 'spotify'])
    expect(sortedToggleableApps({ music: false, youtube: false })).toEqual([
      'spotify',
      'youtubeMusic',
      'music',
      'youtube',
    ])
    expect(sortedToggleableApps({ music: false, spotify: false, youtube: false, youtubeMusic: false })).toEqual([
      'music',
      'spotify',
      'youtube',
      'youtubeMusic',
    ])
  })
  it('hides only explicit false', () => {
    expect(toAppShow({ spotify: false })).toEqual({ ...ALL_APPS_SHOWN, spotify: false })
    expect(toAppShow({ music: 'no' })).toEqual(ALL_APPS_SHOWN)
  })
})
