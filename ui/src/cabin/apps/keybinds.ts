import type { KeybindAction } from '../../shared/host'
import { levelOf, stopFade } from './fade'
import type { MusicPlayer } from './musicWithGame'

/**
 * 遊戲內的音樂按鍵：音量加減一格、播放／暫停，長按音量鍵則上一首／下一首。
 * 作用對象是正在本機播放的播放器；沒有的話，用最後一個在本機播過的
 * （暫停後仍能用按鍵叫它繼續）；從未播過則什麼都不做。
 */

/** 音量一格：5%。 */
export const VOLUME_STEP = 0.05

/** 亮度一格：滑桿的十六分之一（十六下走完整段）。 */
export const BRIGHTNESS_STEP = 1 / 16

/** 按鍵的結果，供畫面顯示：它設定的音量（0 至 1）。 */
export interface VolumeShown {
  volume: number
}

/** 為 `players` 建立按鍵處理；`press` 執行一個動作，`stop` 停止跟隨各播放器。 */
export function keybinds(players: readonly MusicPlayer[]): {
  press(action: KeybindAction): VolumeShown | null
  stop(): void
} {
  let mostRecent: MusicPlayer | null = null
  const unsubscribes = players.map((player) =>
    player.subscribe((started) => {
      if (started) mostRecent = player
    }),
  )
  const target = () => players.find((player) => player.playingHere()) ?? mostRecent

  return {
    press(action) {
      const player = target()
      if (!player) return null
      switch (action) {
        // 亮度屬車機畫面本身，不經播放器處理。
        case 'brightnessDown':
        case 'brightnessUp':
          return null
        case 'nextTrack':
          player.skip(1)
          return null
        case 'previousTrack':
          player.skip(-1)
          return null
        case 'playPause': {
          // 若正被淡變壓著音量，先停淡變並還原選定音量，再切換播放狀態。
          const interrupted = levelOf(player.name) !== undefined
          stopFade(player.name)
          const chosen = player.volume()
          if (interrupted && chosen !== null) player.sendVolume(chosen)
          if (player.playingHere()) player.pauseHere()
          else player.resumeHere()
          return null
        }
        default: {
          // volumeUp／volumeDown：停掉淡變，改以選定音量為準走一格。
          const chosen = player.volume()
          if (chosen === null) return null
          stopFade(player.name)
          const next = stepped(chosen, action === 'volumeUp' ? 1 : -1)
          player.setVolume(next)
          return { volume: next }
        }
      }
    },
    stop() {
      for (const unsubscribe of unsubscribes) unsubscribe()
    },
  }
}

/**
 * 音量走一格並落在格線上：本來在格線上就走相鄰一格，夾在兩格之間
 * 就走到該方向的下一條格線；結果夾在 0 至 1 之間。
 * 格線判定留浮點容差：選定的 0.6 回讀成 0.6000001 仍算在格線上。
 */
export function stepped(volume: number, direction: 1 | -1, step = VOLUME_STEP): number {
  const divisions = Math.round(1 / step)
  const position = volume * divisions
  const nearest = Math.round(position)
  const aligned = Math.abs(position - nearest) < 0.01
  const index = aligned ? nearest + direction : direction > 0 ? Math.ceil(position) : Math.floor(position)
  return Math.min(divisions, Math.max(0, index)) / divisions
}
