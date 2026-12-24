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
import { nextTrafficLight, useTrafficLights } from './trafficLights'
import './routeAlerts.css'

// 行車警示膠囊：圖標＋距離，沿路線提前顯示（Yu 2026-12-23 視覺原則：
// 地圖上除城市名外一律圖標，膠囊只加距離數字）。
// 只做真實資料存在的類別：渡輪、火車（places），與紅綠燈位置
// （trafficLights，受管車道起點即停車線；不顯示即時燈色、不倒數）。
// 測速點 token 未枚舉，一律不假造。

/** 有真實 places 資料的警示類別。 */
const ALERT_KINDS: readonly DestinationKind[] = ['ferry', 'train']

/** 提前多少 GPS 米開始顯示膠囊。 */
const ALERT_WITHIN_M = 8000

/** 紅綠燈膠囊提前多少地面米顯示（停車線距離，沿路線量度）。 */
const TRAFFIC_LIGHT_WITHIN_M = 250

/** 位置吸附粒度（米）：駛出這一格才重算。紅綠燈距離要即時遞減，故取細格。 */
const POSITION_STEP = 10

const snapToStep = (value: number) => Math.round(value / POSITION_STEP) * POSITION_STEP

export function RouteAlerts() {
  const text = useText()
  const places = usePlaces()
  const lights = useTrafficLights()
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
    if (!hasRoute || !snapped) return []
    const progress = liveRouteProgress()
    if (!progress) return []
    type Alert = { kind: DestinationKind | 'traffic-light'; metres: number }
    const found: Alert[] = []
    if (places) {
      const candidates = places.filter((place) => ALERT_KINDS.includes(place.kind))
      const ahead = placesAhead(candidates, progress.spans, progress.progress)
      // 每類只取最近一個，避免膠囊堆疊遮地圖。
      const nearest = new Map<DestinationKind, Alert>()
      for (const entry of ahead) {
        const metres = entry.along * scale
        if (metres > ALERT_WITHIN_M) continue
        if (!nearest.has(entry.place.kind)) nearest.set(entry.place.kind, { kind: entry.place.kind, metres })
      }
      found.push(...nearest.values())
    }
    if (lights) {
      const along = nextTrafficLight(lights, progress.spans, progress.progress)
      if (along !== null && along <= TRAFFIC_LIGHT_WITHIN_M) {
        found.push({ kind: 'traffic-light', metres: along * scale })
      }
    }
    return found.sort((a, b) => a.metres - b.metres)
    // snapped 代表貨車位置格；位置格不變就不重算。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [places, lights, hasRoute, snapped, scale])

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
