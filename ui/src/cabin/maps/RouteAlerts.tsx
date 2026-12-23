import { useMemo } from 'react'
import { useShallow } from 'zustand/react/shallow'
import { formatTripDistance } from '../../shared/format'
import { useLive } from '../state/store'
import { useText } from '../state/text'
import { placesAhead } from './alongRoute'
import { liveRouteProgress } from './liveMap'
import { useMapScale } from './mapData'
import { PlaceBadge } from './PlaceBadge'
import { type DestinationKind, usePlaces } from './places'
import './routeAlerts.css'

// 行車警示膠囊：圖標＋距離，沿路線提前顯示（Yu 2026-12-23 視覺原則：
// 地圖上除城市名外一律圖標，膠囊只加距離數字）。
// 只做自家 places 資料真實存在的類別：渡輪、火車。
// 測速點 token 未枚舉、平交道／收費／交通燈位置未核實，一律不假造，
// 待診斷枚舉後再加對應膠囊。

/** 有真實 places 資料的警示類別。 */
const ALERT_KINDS: readonly DestinationKind[] = ['ferry', 'train']

/** 提前多少 GPS 米開始顯示膠囊。 */
const ALERT_WITHIN_M = 8000

/** 位置吸附粒度（米），同 QuickStop：駛出這一格才重算。 */
const POSITION_STEP = 250

const snapToStep = (value: number) => Math.round(value / POSITION_STEP) * POSITION_STEP

export function RouteAlerts() {
  const text = useText()
  const places = usePlaces()
  const scale = useMapScale()
  const mph = useLive((state) => state.mph)
  const hasRoute = useLive((state) => state.route !== null)
  const snapped = useLive(
    useShallow((state) => {
      const telemetry = state.telemetry
      if (!telemetry) return null
      return [snapToStep(telemetry.x), snapToStep(telemetry.z)] as [number, number]
    }),
  )

  const alerts = useMemo(() => {
    if (!places || !hasRoute || !snapped) return []
    const progress = liveRouteProgress()
    if (!progress) return []
    const candidates = places.filter((place) => ALERT_KINDS.includes(place.kind))
    const ahead = placesAhead(candidates, progress.spans, progress.progress)
    // 每類只取最近一個，避免膠囊堆疊遮地圖。
    const nearest = new Map<DestinationKind, { kind: DestinationKind; metres: number }>()
    for (const entry of ahead) {
      const metres = entry.along * scale
      if (metres > ALERT_WITHIN_M) continue
      if (!nearest.has(entry.place.kind)) nearest.set(entry.place.kind, { kind: entry.place.kind, metres })
    }
    return [...nearest.values()].sort((a, b) => a.metres - b.metres)
    // snapped 代表貨車位置格；位置格不變就不重算。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [places, hasRoute, snapped, scale])

  if (alerts.length === 0) return null
  return (
    <div className="yp-route-alerts" role="status">
      {alerts.map((alert) => (
        <span key={alert.kind} className="yp-route-alert">
          <PlaceBadge kind={alert.kind} />
          <span>{formatTripDistance(alert.metres, text.decimal, mph)}</span>
        </span>
      ))}
    </div>
  )
}
