import { useEffect, useState } from 'react'
import { estimateSecondsLeft, type ProgressSample } from './mapEta'
import { mapKey, pending, roundShown } from './mapRound'
import { useGlidingProgress } from './room/room'
import type { HostStatus, MapStatus } from './useHostStatus'

/**
 * YestPlay 地圖進度彙總（companion 重寫，第 4 批地圖組）。
 * 地圖頁進度條與左欄數值共用同一份計算，永遠一致：目前製作
 * 中的地圖（優先目前遊玩檔案，其次其他檔案）、滑順顯示進度、
 * 本輪總進度、就緒判定與 ETA。
 */
export type Building = Extract<MapStatus, { state: 'building' }>

export interface MapProgress {
  building: Building | null
  /** 製作中地圖識別：'played'、其他地圖的 mapKey，或 null。 */
  buildingWhich: string | null
  /** 有地圖製作中或等待中（等遊戲關閉／記憶體亦計）。 */
  pending: boolean
  /** 目前遊玩檔案地圖已就緒，且無任何地圖待辦。 */
  finished: boolean
  /** 製作中地圖自身顯示進度 0 至 1。 */
  making: number
  /** 本輪顯示進度 0 至 1（進度條與側欄共用）。 */
  shown: number
  /** 本輪預計尚餘秒數；證據不足為 null。 */
  etaSeconds: number | null
}

const ETA_WINDOW_MS = 90_000
const ETA_MIN_GAIN = 0.001
const ETA_MIN_GAP_MS = 5_000

/** ETA 樣本（模組層保存：狀態每秒重渲染 hook）。 */
let samples: ProgressSample[] = []

export function useMapProgress(status: HostStatus | null): MapProgress {
  const played = status?.map ?? { state: 'unknown' as const }
  const profiles = status?.profileMaps ?? []
  const other = profiles.find((each) => each.status.state === 'building')
  const building: Building | null =
    played.state === 'building' ? played : other?.status.state === 'building' ? other.status : null
  const buildingWhich = played.state === 'building' ? 'played' : other ? mapKey(other) : null
  const anyPending = profiles.some((each) => pending(each.status))
  const making = useGlidingProgress(building?.done ?? null, building?.stage ?? null, buildingWhich)
  const shown = roundShown(status, making) ?? making

  // ETA 以主機原始本輪進度取樣（不用滑順動畫值，免扭曲速率），
  // 只在真正製作時取樣；等待時間不計。保留 90 秒窗口。
  const raw = building ? (roundShown(status, building.done) ?? building.done) : null
  useEffect(() => {
    if (raw === null) {
      samples = []
      return
    }
    const now = Date.now()
    const last = samples[samples.length - 1]
    if (last && Math.abs(last.progress - raw) < ETA_MIN_GAIN && now - last.at < ETA_MIN_GAP_MS) return
    samples = [...samples.filter((sample) => now - sample.at <= ETA_WINDOW_MS), { at: now, progress: raw }]
  }, [raw])

  // 製作期間慢速滴答，令停滯時的 ETA 會過期而非凍結。
  const [now, setNow] = useState(() => Date.now())
  useEffect(() => {
    if (!building) return
    const timer = window.setInterval(() => setNow(Date.now()), 5_000)
    return () => window.clearInterval(timer)
  }, [building])

  return {
    building,
    buildingWhich,
    pending: anyPending,
    finished: played.state === 'ready' && !anyPending,
    making,
    shown,
    etaSeconds: building ? estimateSecondsLeft(samples, now) : null,
  }
}
