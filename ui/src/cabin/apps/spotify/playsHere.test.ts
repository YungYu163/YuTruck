import { afterEach, describe, expect, it, vi } from 'vitest'
import type { PageMessage, SpotifyPlayback } from '../../../shared/host'

/** 假扮宿主：收集頁面經 WebView2 送出的訊息，並提供空的 localStorage。 */
function fakeHost() {
  const posted: PageMessage[] = []
  vi.stubGlobal('window', {
    chrome: { webview: { postMessage: (message: PageMessage) => posted.push(message) } },
  })
  vi.stubGlobal('localStorage', { getItem: () => null, setItem: () => {}, removeItem: () => {} })
  return {
    commands: () => posted.flatMap((message) => (message.type === 'spotify' ? [message.command] : [])),
  }
}

// 虛構冷鏈主題歌曲，作播放狀態樣本。
const TRACK = {
  uri: 'spotify:track:minus25degrees00000001',
  name: 'Minus Twenty-Five',
  artists: [{ uri: 'spotify:artist:frostlinecrew0000001', name: 'Frostline Crew' }],
  album: { uri: 'spotify:album:precooling00000000001', name: 'Pre-Cooling' },
  image: null,
  color: '#0b2a3a',
  duration: 240,
  explicit: false,
}

/** Spotify 伺服器回報的播放狀態：在本機、音量 0.6，播放與否由參數定。 */
function serverSays(playing: boolean): SpotifyPlayback {
  return {
    track: TRACK,
    context: null,
    playing,
    position: 30,
    duration: 240,
    shuffle: false,
    repeat: 'off',
    volume: 0.6,
    here: true,
    next: [],
  }
}

afterEach(() => {
  vi.unstubAllGlobals()
  vi.resetModules()
})

describe('Spotify 在本機播放', () => {
  it('以頁內播放器的即時狀態為準，不被稍後才到的伺服器舊訊息推翻', async () => {
    fakeHost()
    const { playingHere, receivePlayback, receiveState, useSpotify } = await import('./spotify')
    receivePlayback(serverSays(true))
    expect(playingHere()).toBe(true)
    // 離開遊戲觸發暫停：頁內播放器即時回報已停。
    receiveState(true, false, false)
    expect(playingHere()).toBe(false)
    expect(useSpotify.getState().playback?.playing).toBe(false)
    // 暫停之前發出、之後才送達的伺服器訊息仍說播放中：不應令它「復活」。
    receivePlayback(serverSays(true))
    expect(playingHere()).toBe(false)
    expect(useSpotify.getState().playback?.playing).toBe(false)
  })

  it('不論畫面顯示如何都照樣要求頁面播放，由頁內播放器自行決定是否已在播', async () => {
    const host = fakeHost()
    const { receivePlayback, resumeHere } = await import('./spotify')
    // 畫面顯示播放中（只有伺服器的說法，頁內尚未回報）：仍然照樣發出要求。
    receivePlayback(serverSays(true))
    resumeHere()
    expect(host.commands()).toEqual([{ action: 'play' }])
  })

  it('淡入淡出在頁內播放器做，Spotify 本身的音量維持所選不動', async () => {
    const host = fakeHost()
    const { receivePlayback } = await import('./spotify')
    const { spotifyPlayer } = await import('./pauseWithGame')
    receivePlayback(serverSays(true))
    spotifyPlayer.sendVolume(0.3)
    spotifyPlayer.sendVolume(0.6)
    expect(host.commands()).toEqual([
      { action: 'fade', level: 0.5 },
      { action: 'fade', level: 1 },
    ])
  })

  it('頁內播放器一開始播放便通知已開始', async () => {
    fakeHost()
    const { receivePlayback, receiveState } = await import('./spotify')
    const { spotifyPlayer } = await import('./pauseWithGame')
    receivePlayback(serverSays(false))
    receiveState(true, false, false)
    const started: boolean[] = []
    const stop = spotifyPlayer.subscribe((now) => started.push(now))
    receiveState(true, true, false)
    stop()
    expect(started).toContain(true)
  })
})
