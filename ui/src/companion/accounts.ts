import { useEffect, useState } from 'react'
import { type HostStatus, appleMusicCheck, spotifyCheck, youtubeCheck } from './useHostStatus'

// 三個音樂／影片服務的登入狀態，只記「登入了沒有」，不碰帳戶內容。
// 開啟時先顯示上次記下的答案，主機一有新消息便更新並存回本機；
// 從未知道的服務，開啟時在背景各問一次。

export interface SignedIn {
  youtube: boolean | null
  spotify: boolean | null
  appleMusic: boolean | null
}

export type Service = keyof SignedIn

interface ServiceSpec {
  /** 主機狀態裡對應的欄位。 */
  statusKey: 'youtubeSignedIn' | 'spotifySignedIn' | 'appleMusicSignedIn'
  /** 背景詢問一次的指令。 */
  ask(): Promise<unknown>
}

const SERVICES: Record<Service, ServiceSpec> = {
  youtube: { statusKey: 'youtubeSignedIn', ask: youtubeCheck },
  spotify: { statusKey: 'spotifySignedIn', ask: spotifyCheck },
  appleMusic: { statusKey: 'appleMusicSignedIn', ask: appleMusicCheck },
}

const SERVICE_IDS = Object.keys(SERVICES) as Service[]

// 儲存鍵沿用舊名，玩家已記下的狀態不會因重寫而遺失。
const STORAGE_KEY = 'westplay.companion.signedIn'

const UNKNOWN: SignedIn = { youtube: null, spotify: null, appleMusic: null }

/** 讀回記下的答案；內容壞掉或不是布林值一律當作未知。 */
function remembered(): SignedIn {
  let raw: Partial<Record<Service, unknown>> | null = null
  try {
    raw = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? 'null') as typeof raw
  } catch {
    return { ...UNKNOWN }
  }
  const result = { ...UNKNOWN }
  for (const id of SERVICE_IDS) {
    if (typeof raw?.[id] === 'boolean') result[id] = raw[id] as boolean
  }
  return result
}

function remember(value: SignedIn): void {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(value))
  } catch {
    // 存不下也無妨：下次主機回報時會再知道。
  }
}

/** 主機今次說了甚麼；沒說的欄位是 null。 */
function fromStatus(status: HostStatus | null): SignedIn {
  const result = { ...UNKNOWN }
  for (const id of SERVICE_IDS) result[id] = status?.[SERVICES[id].statusKey] ?? null
  return result
}

/** 以 fresh 蓋過 fallback，fresh 沒說的保留 fallback。 */
function overlay(fresh: SignedIn, fallback: SignedIn): SignedIn {
  const result = { ...fallback }
  for (const id of SERVICE_IDS) {
    if (fresh[id] !== null) result[id] = fresh[id]
  }
  return result
}

/**
 * 現在所知的登入狀態：主機說的優先，沒說的用記下的。
 * 主機只要說了任何一項，便把合併結果存回本機。
 */
export function useSignedIn(status: HostStatus | null): SignedIn {
  const [atOpen] = useState(remembered)
  const fresh = fromStatus(status)

  useEffect(() => {
    if (SERVICE_IDS.every((id) => fresh[id] === null)) return
    remember(overlay(fresh, remembered()))
    // 以三項答案為鍵：fresh 物件每幀都是新的。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [fresh.youtube, fresh.spotify, fresh.appleMusic])

  return overlay(fresh, atOpen)
}

/** companion 開啟時：從未知道的服務在背景各問一次，失敗不打擾玩家。 */
export function useAskOnce(): void {
  useEffect(() => {
    const known = remembered()
    for (const id of SERVICE_IDS) {
      if (known[id] === null) SERVICES[id].ask().catch(() => {})
    }
  }, [])
}
