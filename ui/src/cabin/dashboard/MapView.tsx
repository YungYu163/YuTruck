import { useShallow } from 'zustand/react/shallow'
import { formatGameTime, formatTripDistance, formatTripTime, roadSpeed } from '../../shared/format'
import { hvtMapMessage } from '../maps/blockedMap'
import { GuidanceCard } from '../maps/GuidanceCard'
import { DashboardMapControls, MapControls } from '../maps/MapControls'
import { MapSearch } from '../maps/MapSearch'
import { nextStop } from '../maps/nextStop'
import { QuickStop } from '../maps/QuickStop'
import { RouteAlerts } from '../maps/RouteAlerts'
import { TrafficLightSelfCheck } from '../maps/TrafficLightSelfCheck'
import { useMapData, useMapScale } from '../maps/mapData'
import { RoadMap } from '../maps/RoadMap'
import { useClockStyle } from '../state/hooks'
import { useLive } from '../state/store'
import { useText } from '../state/text'
import './map.css'
import { cabClock } from '../../shared/host'

/**
 * The map tile (Dashboard and the Maps app): the live map following the truck (with the game's GPS route),
 * the trip's arrival, time and distance left while there's a route, the road's speed limit and the live
 * speed; in the Maps app, turn-by-turn over the map (the Dashboard has its own widget for it). Without map
 * data it shows a drawn stand-in map (dark or daytime, following the appearance) tilted like CarPlay's
 * driving view. `interactive` (the Maps app): the player can move the map, with its buttons; on the
 * Dashboard, it only zooms (its buttons fading while unused).
 * On a map YestPlay doesn't allow (by HVT), it says so instead, in the game's language.
 */
export function MapView({ interactive = false }: { interactive?: boolean }) {
  const speed = useLive((state) => (state.telemetry ? roadSpeed(state.telemetry.speed, state.mph) : 0))
  const limit = useLive((state) => (state.telemetry ? roadSpeed(state.telemetry.navigationSpeedLimit, state.mph) : 0))
  const data = useMapData()
  const hvtMap = useLive((state) => state.hvtMap)
  const chosen = useLive((state) => state.chosenLanguage)
  const text = useText()

  if (hvtMap) {
    return (
      <div className="map-tile map-blocked">
        <svg className="map-blocked-glyph" viewBox="0 0 24 24" aria-hidden>
          <path d="M3.5 6.5 9 4l6 2.5L20.5 4v13.5L15 20l-6-2.5-5.5 2.5Z" />
          <path d="M9 4v13.5M15 6.5V20M3 3l18 18" />
        </svg>
        <p>{hvtMapMessage(chosen ?? hvtMap.language)}</p>
      </div>
    )
  }

  // Layered so the Dashboard's map grows and shrinks by transforms alone (dashboard.css): the tile and its clip
  // stand still, the window (the map's right edge, its zoom pair) slides, the content (the map, centred in what
  // shows of it) slides against it, and the speeds against it all the way, standing still; its shadow in two
  // parts, the left one still, the rest sliding. In the Maps app, all of them simply the tile.
  return (
    <div className={interactive ? 'map-tile yp-map-app' : 'map-tile'}>
      <div className="map-shadow map-shadow-left" aria-hidden />
      <div className="map-shadow-clip" aria-hidden>
        <div className="map-shadow map-shadow-moving" />
      </div>
      <div className="map-clip">
        <div className="map-window">
          <div className="map-content">
            {data ? (
              <RoadMap data={data} interactive={interactive} />
            ) : (
              data === null && (
                <>
                  <div className="map-plane map-dark" />
                  <div className="map-plane map-light" />
                  <div className="puck" aria-hidden>
                    <svg viewBox="0 0 24 24" width="22" height="22">
                      <path d="M12 3 19 20l-7-4-7 4Z" fill="#fff" />
                    </svg>
                  </div>
                </>
              )
            )}
            <div className="map-shade" />
            <TripPill card={interactive} />
          </div>
          <div className="map-still">
            <div className="speed-stack">
              {limit > 0 && (
                <div
                  className={limit >= 100 ? 'speed-limit three-digits' : 'speed-limit'}
                  aria-label={text.speedLimit(limit)}
                >
                  {limit}
                </div>
              )}
              {speed > 0 && <div className={`speed-badge${limit > 0 && speed > limit ? ' over' : ''}`}>{speed}</div>}
              {interactive && limit > 0 && speed > limit && (
                <div className="yp-over-limit" role="status">
                  {text.speedLimit(limit)}
                </div>
              )}
            </div>
          </div>
          {interactive && <GuidanceCard variant="banner" />}
          {data && interactive && <MapControls />}
          {data && !interactive && <DashboardMapControls />}
          {data && interactive && <MapSearch />}
          {data && interactive && <RouteAlerts />}
          {data && interactive && <QuickStop />}
          {data && interactive && <TrafficLightSelfCheck />}
        </div>
      </div>
    </div>
  )
}

/**
 * The trip, while the game's GPS has a route: when the truck arrives (on the game's clock), the time and
 * the distance left, as the game itself counts them (its time scale and its map's scale, so the same as
 * its own GPS shows). With a stop of the player's ahead, the time to it first ("30 min | 3 h 5 min"), the
 * next one's only, the one after once it's reached (owner 2026-10-21).
 */
function TripPill({ card = false }: { card?: boolean }) {
  const text = useText()
  const scale = useMapScale()
  const clock = useClockStyle()
  const trip = useLive(
    useShallow((state) => {
      const telemetry = state.telemetry
      if (!telemetry || telemetry.navigationDistance <= 0) return null
      const minutes = telemetry.navigationTime / 60
      const stop = state.route
        ? nextStop(
            state.routeStops,
            state.route.distances,
            state.routeNext,
            telemetry.navigationDistance,
            telemetry.navigationTime,
          )
        : null
      const total = formatTripTime(minutes, text)
      // 雙口徑：遊戲時間（遙測 navigationTime，遊戲時鐘分鐘）與真實時間
      // （遊戲分鐘除以地圖比例 scale，比例來自地圖自帶 manifest.scale，
      // 舊地圖用 ETS2 預設 19；城市內時間比例不同，故真實口徑標 ≈）。
      const real = formatTripTime(minutes / scale, text)
      const dual = `${text.gameTimeLabel ?? 'game'} ${total} · ${text.realTimeLabel ?? 'real'} ≈${real}`
      return [
        formatGameTime(Math.round(cabClock(telemetry, state.clockShift) + minutes), clock),
        stop ? `${formatTripTime(stop.minutes, text)} | ${dual}` : dual,
        formatTripDistance(telemetry.navigationDistance, text.decimal, state.mph),
      ]
    }),
  )
  if (!trip) return null
  const [arrival, time, distance] = trip
  if (card) {
    return (
      <div className="eta-pill yp-arrival-card">
        <span className="yp-arrival-main">
          <b>{arrival}</b> {text.arrival}
        </span>
        <span className="yp-arrival-sub">
          {time} <span className="dot">·</span> {distance}
        </span>
      </div>
    )
  }
  return (
    <div className="eta-pill glass">
      <b>{arrival}</b> {text.arrival} <span className="dot">·</span> {time} <span className="dot">·</span> {distance}
    </div>
  )
}
