import { useEffect, useState } from 'react'
import { call, on } from './bridge'
import { hostFreshness, type HostFreshness } from './hostFreshness'
import { followRound } from './mapRound'
import type { GameKind } from './setup'

/**
 * 主機狀態。
 * 主機約每秒發送一次狀態；本檔訂閱 host-status、記錄最後到達
 * 時間供新鮮度與診斷使用，並把每份狀態轉交地圖進度彙總。
 * 型別欄位鏡像主機側 Status，名稱與值域不變；
 * 開啟邏輯不在此處，setYestplayOpen 只轉發指令，原封不動。
 */

// ── 狀態組成型別 ──────────────────────────────────────────────────

export interface Adapter {
  id: string
  name: string
}

export type MapStage = 'reading' | 'drawing' | 'tiles' | 'saving'

export type MapStatus =
  | { state: 'unknown' }
  | { state: 'noGame' }
  | { state: 'ready' }
  | { state: 'building'; done: number; stage: MapStage }
  | { state: 'waitingForGame'; stopped?: boolean }
  | { state: 'waitingForMemory'; needed: number; free: number }
  | { state: 'notAllowed' }
  | { state: 'failed'; error: string }
  | { state: 'queued' }

export interface ProfileMap {
  game: GameKind
  dir: string
  folder: string
  status: MapStatus
  map?: string
  mapMods?: string[]
  unreadable?: number
  leftOut?: string[]
  truckersmp?: boolean
  promods?: boolean
}

// ── 主機狀態本體 ──────────────────────────────────────────────────

export interface HostStatus {
  webviewVersion: string
  adapter: string | null
  cabAdapter: string | null
  gameAdapter: string | null
  adapters: Adapter[]
  framesPerSecond: number
  droppedTotal: number
  gameConnected: boolean
  game: GameKind | null
  screenDrawing: boolean
  truckSupported: boolean | null
  coachSpeakers: number | null
  gameElevated: boolean
  yestplayOpen: boolean | null
  youtubeSignedIn: boolean | null
  youtubeSigningIn: boolean
  spotifySignedIn: boolean | null
  spotifySigningIn: boolean
  appleMusicSignedIn: boolean | null
  appleMusicSigningIn: boolean
  map: MapStatus
  mapFolder: string | null
  mapBuilt: number | null
  profileMaps: ProfileMap[]
  error: string | null
}

// ── 到達時間與新鮮度 ──────────────────────────────────────────────

/** 最近一份主機狀態到達的時刻；本次執行尚未收到時為 null。 */
let lastStatusAtMs: number | null = null
/** 本模組載入的時刻，供新鮮度判斷啟動初期的沉默。 */
const moduleStartedAtMs = Date.now()

/** 距上次主機狀態的毫秒數；本次執行從未收到時為 null（診斷報告用）。 */
export function hostStatusAgeMs(now = Date.now()): number | null {
  return lastStatusAtMs === null ? null : Math.max(0, now - lastStatusAtMs)
}

/** 把毫秒年齡換算成整秒；從未收到狀態時維持 null。 */
function ageSecondsFromMs(ageMs: number | null): number | null {
  return ageMs === null ? null : Math.floor(ageMs / 1000)
}

/** 每秒重算新鮮度，主機沉默時左欄不再假裝在線。 */
export function useHostFreshness(): { freshness: HostFreshness; ageSeconds: number | null } {
  const [tickMs, setTickMs] = useState(() => Date.now())
  useEffect(() => {
    const intervalId = window.setInterval(() => setTickMs(Date.now()), 1000)
    return () => window.clearInterval(intervalId)
  }, [])
  const ageMs = hostStatusAgeMs(tickMs)
  return {
    freshness: hostFreshness(ageMs, tickMs - moduleStartedAtMs),
    ageSeconds: ageSecondsFromMs(ageMs),
  }
}

// ── 狀態訂閱 ──────────────────────────────────────────────────────

/** 最新主機狀態；首次到達前為 null。 */
export function useHostStatus(): HostStatus | null {
  const [status, setStatus] = useState<HostStatus | null>(null)
  useEffect(
    () =>
      on<HostStatus>('host-status', (incoming) => {
        lastStatusAtMs = Date.now()
        followRound(incoming)
        setStatus(incoming)
      }),
    [],
  )
  return status
}

// ── 主機指令 ──────────────────────────────────────────────────────

/** 建立一個無參數、無回傳值的主機指令轉發函數。 */
const voidHostCommand = (name: string) => (): Promise<void> => call(name)

export const youtubeSignIn = voidHostCommand('youtube_sign_in')
export const youtubeSignOut = voidHostCommand('youtube_sign_out')
export const youtubeCheck = voidHostCommand('youtube_check')
export const spotifySignIn = voidHostCommand('spotify_sign_in')
export const spotifySignOut = voidHostCommand('spotify_sign_out')
export const spotifyCheck = voidHostCommand('spotify_check')
export const appleMusicSignIn = voidHostCommand('apple_music_sign_in')
export const appleMusicSignOut = voidHostCommand('apple_music_sign_out')
export const appleMusicCheck = voidHostCommand('apple_music_check')
export const openSupportPage = voidHostCommand('open_support_page')

export type Social = 'youtube' | 'discord' | 'patreon'

export function openSocial(site: Social): Promise<void> {
  return call('open_social', { site })
}

export type CreditPage = 'westplay' | 'source'

export function openCreditPage(page: CreditPage): Promise<void> {
  return call('open_credit_page', { page })
}

export function appLogPlace(): Promise<string | null> {
  return call('app_log_place')
}

/** 開關駕駛室螢幕：只轉發指令，開啟邏輯原封不動。 */
export function setYestplayOpen(open: boolean): Promise<void> {
  return call('set_yestplay_open', { open })
}
