import { useCallback, useEffect, useRef, useState } from 'react'
import type { IconStyle } from '../shared/customize'
import type { AppShow } from '../shared/appShow'
import type { Equalizer } from '../shared/host'
import { call, on } from './bridge'
import { recordDiagnosticError } from './diagnostics'
import { SerialQueue } from './settingsQueue'

/**
 * 玩家設定狀態（第 7 批收尾，獨立重寫）。
 * 型別鏡像主機側 Settings，欄位與值域不變；
 * 載入失敗以退避重試（1／2／4／8 秒封頂，共五次嘗試），
 * 儲存經佇列逐一執行，樂觀更新，失敗回滾至主機保留值，
 * 較新的變更或 settings-changed 事件永遠勝過舊回應。
 */
export interface Settings {
  interaction: {
    key: KeyCode
    mode: InteractionMode
    sensitivity: number
  }
  keybinds: Record<KeybindId, Binding>
  screen: {
    truckStrip: TruckStrip
    frameRate: FrameRate
  }
  look: {
    wallpaper: string | null
    iconSet: string | null
    iconStyle: IconStyle
  }
  graphics: {
    gpu: string | null
  }
  sound: {
    equalizer: Equalizer
    custom: boolean
    coach: CoachSpeakers
  }
  map: {
    buildings: boolean
    roads: boolean
    fast: boolean
    perfMode: PerfMode
  }
  language: string | null
  apps: AppShow
}

export type CoachSpeakers = 'driver' | 'passengers'
export type TruckStrip = 'auto' | 'off'
export type PerfMode = 'low' | 'balanced' | 'high'
export type FrameRate = 'fps30' | 'fps60'
export type KeyCode = number
export type KeyPreset = 'leftAlt' | 'rightCtrl' | 'mouseBack' | 'mouseForward'
export type InteractionMode = 'hold' | 'toggle'
export type KeybindId = 'volumeUp' | 'volumeDown' | 'playPause' | 'brightnessDown' | 'brightnessUp'

export const KEY_PRESETS: Record<KeyPreset, KeyCode> = {
  leftAlt: 0xa4,
  rightCtrl: 0xa3,
  mouseBack: 0x05,
  mouseForward: 0x06,
}

export const DEFAULT_KEY = KEY_PRESETS.leftAlt

export const KEYBIND_IDS: KeybindId[] = ['volumeDown', 'playPause', 'volumeUp', 'brightnessDown', 'brightnessUp']

export interface Binding {
  key: KeyCode
  withInteractionKey: boolean
}

export const SENSITIVITY = { min: 0.5, max: 3, step: 0.1 }

export interface SettingsState {
  settings: Settings | null
  update(settings: Settings): Promise<void>
  error: string | null
}

const LOAD_ATTEMPTS = 5
const retryDelayMs = (attempt: number) => Math.min(8000, 1000 * 2 ** attempt)

export function useSettings(): SettingsState {
  const [settings, setSettings] = useState<Settings | null>(null)
  const [error, setError] = useState<string | null>(null)
  const queue = useRef(new SerialQueue())
  const generation = useRef(0)

  useEffect(() => {
    let alive = true
    let timer: ReturnType<typeof setTimeout> | null = null

    const load = (attempt: number) => {
      const mine = generation.current
      call<Settings>('get_settings').then(
        (loaded) => {
          if (!alive || generation.current !== mine) return
          setSettings(loaded)
          setError(null)
        },
        (failure: unknown) => {
          if (!alive) return
          recordDiagnosticError(failure)
          setError(String(failure))
          if (attempt + 1 < LOAD_ATTEMPTS) timer = setTimeout(() => load(attempt + 1), retryDelayMs(attempt))
        },
      )
    }
    load(0)

    const unsubscribe = on<Settings>('settings-changed', (changed) => {
      generation.current += 1
      setSettings(changed)
    })
    return () => {
      alive = false
      if (timer !== null) clearTimeout(timer)
      unsubscribe()
    }
  }, [])

  const update = useCallback(async (next: Settings) => {
    const mine = ++generation.current
    const isCurrent = () => generation.current === mine
    setSettings(next)
    await queue.current.run(async () => {
      try {
        const saved = await call<Settings>('update_settings', { settings: next })
        if (isCurrent()) {
          setSettings(saved)
          setError(null)
        }
      } catch (failure) {
        recordDiagnosticError(failure)
        if (isCurrent()) setError(String(failure))
        try {
          const kept = await call<Settings>('get_settings')
          if (isCurrent()) setSettings(kept)
        } catch (rollbackFailure) {
          recordDiagnosticError(rollbackFailure)
        }
      }
    })
  }, [])

  return { settings, update, error }
}
