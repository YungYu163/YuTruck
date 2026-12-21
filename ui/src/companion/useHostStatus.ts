import { useEffect, useState } from 'react'
import { call, on } from './bridge'
import { hostFreshness, type HostFreshness } from './hostFreshness'
import { followRound } from './mapRound'
import type { GameKind } from './setup'

/**
 * 主機狀態（第 7 批收尾，獨立重寫）。
 * 主機約每秒發送一次狀態；本檔訂閱 host-status、
 * 記錄最後到達時間供新鮮度與診斷使用，並轉交地圖進度彙總。
 * 型別欄位鏡像主機側 Status，名稱與值域不變；
 * 開啟邏輯不在此處，setWestplayOpen 只轉發指令原封不動。
 */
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
  westplayOpen: boolean | null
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

export interface Adapter {
  id: string
  name: string
}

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

let lastArrivedAt: number | null = null
const runStartedAt = Date.now()

/** 距上次主機狀態的毫秒數；本次執行從未收到時為 null（診斷報告用）。 */
export function hostStatusAgeMs(now = Date.now()): number | null {
  return lastArrivedAt === null ? null : Math.max(0, now - lastArrivedAt)
}

/** 每秒重算新鮮度，主機沉默時左欄不再假裝在線。 */
export function useHostFreshness(): { freshness: HostFreshness; ageSeconds: number | null } {
  const [now, setNow] = useState(() => Date.now())
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 1000)
    return () => window.clearInterval(timer)
  }, [])
  const ageMs = hostStatusAgeMs(now)
  return {
    freshness: hostFreshness(ageMs, now - runStartedAt),
    ageSeconds: ageMs === null ? null : Math.floor(ageMs / 1000),
  }
}

/** 最新主機狀態；首次到達前為 null。 */
export function useHostStatus(): HostStatus | null {
  const [status, setStatus] = useState<HostStatus | null>(null)
  useEffect(
    () =>
      on<HostStatus>('host-status', (next) => {
        lastArrivedAt = Date.now()
        followRound(next)
        setStatus(next)
      }),
    [],
  )
  return status
}

const command = (name: string) => (): Promise<void> => call(name)

export const youtubeSignIn = command('youtube_sign_in')
export const youtubeSignOut = command('youtube_sign_out')
export const youtubeCheck = command('youtube_check')
export const spotifySignIn = command('spotify_sign_in')
export const spotifySignOut = command('spotify_sign_out')
export const spotifyCheck = command('spotify_check')
export const appleMusicSignIn = command('apple_music_sign_in')
export const appleMusicSignOut = command('apple_music_sign_out')
export const appleMusicCheck = command('apple_music_check')
export const openSupportPage = command('open_support_page')

export type Social = 'youtube' | 'discord' | 'patreon'

export function openSocial(site: Social): Promise<void> {
  return call('open_social', { site })
}

export function appLogPlace(): Promise<string | null> {
  return call('app_log_place')
}

/** 開關駕駛室螢幕：只轉發指令，開啟邏輯原封不動。 */
export function setWestplayOpen(open: boolean): Promise<void> {
  return call('set_westplay_open', { open })
}
