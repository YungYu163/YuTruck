import { useCallback, useEffect, useRef, useState } from 'react'
import type { IconStyle } from '../shared/customize'
import type { AppShow } from '../shared/appShow'
import type { Equalizer } from '../shared/host'
import { call, on } from './bridge'
import { recordDiagnosticError } from './diagnostics'
import { SerialQueue } from './settingsQueue'

/**
 * 玩家設定狀態。
 * 型別鏡像主機側 Settings，欄位與值域不變。載入失敗時以退避
 * 間隔重試（1／2／4／8 秒封頂，共五次嘗試）；儲存經佇列逐一
 * 執行並先樂觀更新，失敗時回滾至主機保留的值。較新的變更或
 * settings-changed 事件永遠勝過舊回應，舊回應不會覆蓋新狀態。
 */

// ── 設定值域 ──────────────────────────────────────────────────────

export type CoachSpeakers = 'driver' | 'passengers'
export type TruckStrip = 'auto' | 'off'
export type PerfMode = 'low' | 'balanced' | 'high'
export type FrameRate = 'fps30' | 'fps60'
export type KeyCode = number
export type KeyPreset = 'leftAlt' | 'rightCtrl' | 'mouseBack' | 'mouseForward'
export type InteractionMode = 'hold' | 'toggle'
export type KeybindId = 'volumeUp' | 'volumeDown' | 'playPause' | 'brightnessDown' | 'brightnessUp'
/** 打字輸入法：在 companion 預先選定，進遊戲選欄位時自動切換。 */
export type InputMethod = 'system' | 'pinyin' | 'cangjie' | 'quick' | 'zhuyin' | 'cantonese' | 'english'

/** 一個按鍵綁定：按鍵本身，以及是否需同時按住互動鍵。 */
export interface Binding {
  key: KeyCode
  withInteractionKey: boolean
}

// ── 設定本體 ──────────────────────────────────────────────────────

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
  /** 舊設定檔可能未有此欄位；缺省即跟隨 Windows 目前輸入法。 */
  inputMethod?: InputMethod
}

// ── 預設值與範圍 ──────────────────────────────────────────────────

export const KEY_PRESETS: Record<KeyPreset, KeyCode> = {
  leftAlt: 0xa4,
  rightCtrl: 0xa3,
  mouseBack: 0x05,
  mouseForward: 0x06,
}

export const DEFAULT_KEY = KEY_PRESETS.leftAlt

export const KEYBIND_IDS: KeybindId[] = ['volumeDown', 'playPause', 'volumeUp', 'brightnessDown', 'brightnessUp']

export const SENSITIVITY = { min: 0.5, max: 3, step: 0.1 }

// ── 對外狀態 ──────────────────────────────────────────────────────

export interface SettingsState {
  settings: Settings | null
  update(settings: Settings): Promise<void>
  error: string | null
}

// ── 載入重試 ──────────────────────────────────────────────────────

const LOAD_ATTEMPTS = 5
const LOAD_RETRY_CAP_MS = 8000

/** 載入重試的退避間隔：逐次加倍，封頂八秒。 */
function loadRetryDelayMs(attempt: number): number {
  return Math.min(LOAD_RETRY_CAP_MS, 1000 * 2 ** attempt)
}

/** 把失敗記入診斷記錄，並回傳可顯示的錯誤文字。 */
function describeFailure(failure: unknown): string {
  recordDiagnosticError(failure)
  return String(failure)
}

// ── Hook ──────────────────────────────────────────────────────────

export function useSettings(): SettingsState {
  const [settings, setSettings] = useState<Settings | null>(null)
  const [error, setError] = useState<string | null>(null)
  // 儲存佇列：確保多次更新逐一送往主機，不會互相交錯。
  const saveQueue = useRef(new SerialQueue())
  // 修訂編號：每次外部變更或新儲存都會推進，舊回應據此被辨識為過期。
  const revision = useRef(0)

  useEffect(() => {
    let mounted = true
    let retryTimer: ReturnType<typeof setTimeout> | null = null

    const attemptLoad = (attempt: number): void => {
      const revisionAtStart = revision.current
      call<Settings>('get_settings').then(
        (loaded) => {
          // 載入期間已有較新的變更或事件：這份結果已過期，不採用。
          if (!mounted || revision.current !== revisionAtStart) return
          setSettings(loaded)
          setError(null)
        },
        (failure: unknown) => {
          if (!mounted) return
          setError(describeFailure(failure))
          if (attempt + 1 < LOAD_ATTEMPTS) {
            retryTimer = setTimeout(() => attemptLoad(attempt + 1), loadRetryDelayMs(attempt))
          }
        },
      )
    }
    attemptLoad(0)

    const stopListening = on<Settings>('settings-changed', (changed) => {
      revision.current += 1
      setSettings(changed)
    })

    return () => {
      mounted = false
      if (retryTimer !== null) clearTimeout(retryTimer)
      stopListening()
    }
  }, [])

  const update = useCallback(async (next: Settings) => {
    const myRevision = ++revision.current
    const stillCurrent = () => revision.current === myRevision
    // 先樂觀顯示新設定，儲存結果回來後再以主機回傳值為準。
    setSettings(next)
    await saveQueue.current.run(async () => {
      try {
        const saved = await call<Settings>('update_settings', { settings: next })
        if (stillCurrent()) {
          setSettings(saved)
          setError(null)
        }
      } catch (failure) {
        const message = describeFailure(failure)
        if (stillCurrent()) setError(message)
        // 回滾：重新讀取主機保留的值，令畫面回到真實狀態。
        try {
          const kept = await call<Settings>('get_settings')
          if (stillCurrent()) setSettings(kept)
        } catch (rollbackFailure) {
          recordDiagnosticError(rollbackFailure)
        }
      }
    })
  }, [])

  return { settings, update, error }
}
