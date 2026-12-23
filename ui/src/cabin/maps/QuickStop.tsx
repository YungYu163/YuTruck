import { useEffect, useMemo, useState } from 'react'
import { useShallow } from 'zustand/react/shallow'
import { formatTripDistance, formatTripTime } from '../../shared/format'
import type { RouteAnswer } from '../../shared/host'
import { useLive } from '../state/store'
import { type Strings, useText } from '../state/text'
import { placesAhead } from './alongRoute'
import { endPlacePreview, liveRouteProgress, previewPlaceOnMap } from './liveMap'
import { useMapScale } from './mapData'
import { PlaceBadge } from './PlaceBadge'
import {
  type Destination,
  type DestinationKind,
  distanceTo,
  nameOf,
  nearestOfKind,
  usePlaces,
} from './places'
import { toLngLat } from './projection'
import { useRecents } from './recents'
import { askDetours, changeRoute } from './routeChange'
import './quickStop.css'

// 沿路線快速停靠：駕駛途中不用開搜尋面板，右下入口按鈕按下才彈出面板，
// 四類（油站／休息／維修／車庫）沿目前路線由近至遠排列，點 + 即加入
// 停靠點、免二次確認，可連續加多個，面板不自動關閉，玩家自己關。
// 資料層複用既有 placesAhead／askDetours／changeRoute，不另建索引。
// 停靠點是遊戲的途徑點，到達後由遊戲推進到下一個（TripPill 的
// nextStop 已按此顯示），本元件不另行清除。

/** 快速停靠的四類；休息涵蓋休息區與酒店。 */
const CATEGORIES: ReadonlyArray<{ id: string; kinds: DestinationKind[]; labelKind: DestinationKind }> = [
  { id: 'fuel', kinds: ['fuel'], labelKind: 'fuel' },
  { id: 'rest', kinds: ['parking', 'hotel'], labelKind: 'parking' },
  { id: 'service', kinds: ['service'], labelKind: 'service' },
  { id: 'garage', kinds: ['garage'], labelKind: 'garage' },
]

/** 每類最多列多少個，免得清單長到滑不完。 */
const LIST_LIMIT = 8

/** 位置吸附粒度（米）：與 Destinations 相同，駛出這一格清單才重算。 */
const POSITION_STEP = 250

/** 低油量提示門檻：續航低於此公里數，入口按鈕轉琥珀色。 */
const LOW_FUEL_RANGE_KM = 120

/**
 * 未購買車庫周圍多少米內的油站／維修／休息，視為車庫自用設施不推介。
 * 車庫 prefab 內的油泵與維修位會被地圖管線輸出成公開地點，其導航節點
 * 落在車庫入口，點了會被帶進未購買的車庫（2026-12-23 Helsingborg 實機）。
 * 管線層已在 collect_prefab_markers 抑制同 prefab 的此類標記；此處再擋
 * 一層，令已準備好的舊地圖資料即時生效，不必重跑地圖準備。
 */
const GARAGE_FACILITY_REACH_M = 200

const snapToStep = (value: number) => Math.round(value / POSITION_STEP) * POSITION_STEP

interface Row {
  place: Destination
  /** 沿路線距離（米）；無路線時為直線距離。 */
  distance: number
  /** 偏離路線距離（米）；無路線時為 null。 */
  off: number | null
}

export function QuickStop() {
  const text = useText()
  const [open, setOpen] = useState(false)
  const [category, setCategory] = useState(CATEGORIES[0].id)
  const [added, setAdded] = useState<ReadonlySet<string>>(new Set())
  const [busy, setBusy] = useState<string | null>(null)
  const [message, setMessage] = useState<{ text: string; failed: boolean } | null>(null)
  const [previewNode, setPreviewNode] = useState<string | null>(null)
  const [stopView, setStopView] = useState(0)
  const places = usePlaces()
  const ownedGarages = useLive((state) => state.ownedGarages)
  const scale = useMapScale()
  const mph = useLive((state) => state.mph)
  const hasRoute = useLive((state) => state.route !== null)
  const onJob = useLive((state) => state.job !== null)
  const lowFuel = useLive((state) => {
    const range = state.telemetry?.fuelRange ?? 0
    return range > 0 && range < LOW_FUEL_RANGE_KM
  })
  const snapped = useLive(
    useShallow((state) => {
      const telemetry = state.telemetry
      if (!telemetry) return null
      return [snapToStep(telemetry.x), snapToStep(telemetry.z)] as [number, number]
    }),
  )
  const from = snapped ? toLngLat(snapped[0], snapped[1]) : null
  const remember = useRecents((state) => state.remember)
  // 已加停靠總覽：routeStops 是停靠點在路線中的索引，距離／時間按
  // nextStop 同一比例口徑逐站算（遊戲只給全程時間，按距離分攤）。
  // 路線節點不帶名稱，故只顯示第幾站／共幾站與距離時間，不編站名。
  const upcomingStopsKey = useLive((state) => {
    const telemetry = state.telemetry
    if (!state.route || !telemetry || telemetry.navigationDistance <= 0) return ''
    const left = telemetry.navigationDistance
    const seconds = telemetry.navigationTime
    return state.routeStops
      .filter((stop) => stop >= state.routeNext)
      .map((stop) => {
        const distance = left - (state.route?.distances[stop] ?? left)
        return `${Math.round(distance)}:${Math.round(((seconds / 60) * distance) / left)}`
      })
      .filter((entry) => !entry.startsWith('-') && !entry.startsWith('0:'))
      .join(',')
  })
  const upcomingStops = upcomingStopsKey
    ? upcomingStopsKey.split(',').map((entry) => {
        const [distance, minutes] = entry.split(':').map(Number)
        return { distance, minutes }
      })
    : []
  const stopIndex = Math.min(stopView, Math.max(0, upcomingStops.length - 1))
  const viewedStop = upcomingStops[stopIndex]

  const active = CATEGORIES.find((entry) => entry.id === category) ?? CATEGORIES[0]

  // 面板開著才計算清單；關著時不做任何沿路線運算，入口只看油量。
  const rows = useMemo<Row[]>(() => {
    if (!open || !places) return []
    // 車庫類只列玩家已購買的（同 Destinations 的 ownGarages 原則）；
    // 其他類別剔除未購買車庫自用的油泵／維修／休息設施。
    const unownedGarages = places.filter(
      (place) => place.kind === 'garage' && !(place.cityId !== undefined && ownedGarages.includes(place.cityId)),
    )
    const usable = (place: Destination) => {
      if (place.kind === 'garage') {
        return place.cityId !== undefined && ownedGarages.includes(place.cityId)
      }
      return !unownedGarages.some(
        (garage) =>
          place.node === garage.node ||
          place.also === garage.node ||
          place.node === garage.also ||
          distanceTo(place, garage.at) <= GARAGE_FACILITY_REACH_M,
      )
    }
    const progress = hasRoute ? liveRouteProgress() : null
    if (progress) {
      return placesAhead(places, progress.spans, progress.progress)
        .filter((entry) => active.kinds.includes(entry.place.kind) && usable(entry.place))
        .slice(0, LIST_LIMIT)
        .map((entry) => ({ place: entry.place, distance: entry.along, off: entry.off }))
    }
    // 無路線：退回最近地點（直線距離），點 + 直接前往該處。
    const nearest = active.kinds.flatMap((kind) => nearestOfKind(places, kind, from, LIST_LIMIT * 2))
    return nearest
      .filter(usable)
      .map((place) => ({ place, distance: distanceTo(place, from), off: null }))
      .sort((a, b) => a.distance - b.distance)
      .slice(0, LIST_LIMIT)
    // snapped 代表貨車位置格；位置格不變就不重算。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, places, hasRoute, active, snapped, ownedGarages])

  const detours = useDetourSeconds(rows, hasRoute)

  // +／剔號 toggle：未加點 + 加入，已加點剔號取消（可再點 + 加回，
  // 本身可逆，故不彈二次確認）。狀態只在遊戲答覆 done 後才變；
  // 失敗顯示原因並回復原狀態，不假裝成功。進行中該鈕轉圈、其餘
  // 停用（主機一次只處理一個路線請求，避免互相取代）。
  const toggle = async (place: Destination) => {
    if (busy) return
    const isAdded = added.has(place.node)
    setBusy(place.node)
    setMessage(null)
    if (isAdded) {
      const answer = await changeRoute('removeStop', place.node)
      setBusy(null)
      if (answer === 'done' || answer === 'alreadyThere') {
        // alreadyThere：本來就不是途經點，已是取消後的狀態，據實同步。
        setAdded((current) => {
          const next = new Set(current)
          next.delete(place.node)
          return next
        })
        setMessage({ text: text.destinations.done.removeStop ?? 'Stop removed', failed: false })
      } else {
        setMessage({ text: answerMessage(answer, text), failed: true })
      }
      return
    }
    const action = hasRoute || onJob ? 'addStop' : 'go'
    const answer = await changeRoute(action, place.node)
    setBusy(null)
    if (answer === 'done') {
      remember(place)
      setAdded((current) => new Set(current).add(place.node))
      setMessage({ text: text.destinations.done[action], failed: false })
    } else if (answer === 'alreadyThere') {
      setAdded((current) => new Set(current).add(place.node))
      setMessage({ text: text.destinations.alreadyThere, failed: false })
    } else {
      setMessage({ text: answerMessage(answer, text), failed: true })
    }
  }

  // 點清單地點（非 +／剔號）：地圖平移縮放到該處看它在哪裏；
  // 回正箭頭一鍵回跟隨，關面板亦自動回跟隨（endPlacePreview）。
  const preview = (place: Destination) => {
    setPreviewNode(place.node)
    previewPlaceOnMap(place.at)
  }

  const close = () => {
    setOpen(false)
    setPreviewNode(null)
    endPlacePreview()
  }

  if (!open) {
    // 入口只用圖標（Yu 原則：地圖除城市名外一概圖標），文字只留
    // aria-label 供輔助功能；圖標是自家繪製的路線加停靠針加 +。
    // 位置在右下速度堆疊下方（quickStop.css），不壓限速牌與實時速度。
    return (
      <button
        type="button"
        className={`yp-quickstop-entry${lowFuel ? ' low-fuel' : ''}`}
        aria-label={text.destinations.alongRoute}
        onClick={() => setOpen(true)}
      >
        <svg viewBox="0 0 48 48" aria-hidden="true">
          <path
            d="M10 38c8 0 8-10 16-10s8-8 12-12"
            fill="none"
            stroke="currentColor"
            strokeWidth="4"
            strokeLinecap="round"
            strokeDasharray="1 7"
          />
          <circle cx="10" cy="38" r="4.5" fill="currentColor" />
          <path
            d="M38 6c-5 0-9 4-9 9 0 6.5 9 15 9 15s9-8.5 9-15c0-5-4-9-9-9Z"
            fill="currentColor"
          />
          <path d="M38 11v8M34 15h8" stroke="#08222a" strokeWidth="3.4" strokeLinecap="round" />
        </svg>
      </button>
    )
  }

  return (
    <div className="yp-quickstop-panel" role="dialog" aria-label={text.destinations.alongRoute}>
      <div className="yp-quickstop-head">
        <h2>{text.destinations.alongRoute}</h2>
        <button
          type="button"
          className="yp-quickstop-close"
          aria-label={text.close}
          onClick={close}
        >
          <svg viewBox="0 0 24 24" aria-hidden="true">
            <path d="m7 7 10 10M17 7 7 17" />
          </svg>
        </button>
      </div>
      {viewedStop && (
        <div className="yp-quickstop-stops" role="status">
          <button
            type="button"
            aria-label="<"
            disabled={stopIndex === 0}
            onClick={() => setStopView(stopIndex - 1)}
          >
            ‹
          </button>
          <span>
            {stopIndex + 1}/{upcomingStops.length}
            {' · '}
            {formatTripDistance(viewedStop.distance, text.decimal, mph)}
            {' · '}
            {formatTripTime(viewedStop.minutes, text)}
          </span>
          <button
            type="button"
            aria-label=">"
            disabled={stopIndex >= upcomingStops.length - 1}
            onClick={() => setStopView(stopIndex + 1)}
          >
            ›
          </button>
        </div>
      )}
      <div className="yp-quickstop-categories">
        {CATEGORIES.map((entry) => (
          <button
            key={entry.id}
            type="button"
            className={entry.id === category ? 'selected' : ''}
            onClick={() => setCategory(entry.id)}
          >
            <PlaceBadge kind={entry.labelKind} />
            <span>{text.destinations.kinds[entry.labelKind]}</span>
          </button>
        ))}
      </div>
      {message && (
        <p className={`yp-quickstop-message${message.failed ? ' failed' : ''}`} role="status">
          {message.text}
        </p>
      )}
      <div className="yp-quickstop-list">
        {places === undefined && <p className="yp-quickstop-note">{text.destinations.loading}</p>}
        {places === null && <p className="yp-quickstop-note">{text.destinations.noPlaces}</p>}
        {places && rows.length === 0 && <p className="yp-quickstop-note">{text.destinations.noResults}</p>}
        {rows.map((row) => {
          const kindName = text.destinations.kinds[row.place.kind]
          const name = nameOf(row.place, kindName)
          const detour = detours.get(row.place)
          const detail = [
            row.place.city !== name ? row.place.city : null,
            detour !== undefined ? `+${formatTripTime(Math.max(1, (detour * scale) / 60), text)}` : null,
          ]
            .filter(Boolean)
            .join(' · ')
          const isAdded = added.has(row.place.node)
          const isBusy = busy === row.place.node
          return (
            <div
              key={row.place.node}
              className={`yp-quickstop-row${previewNode === row.place.node ? ' previewing' : ''}`}
            >
              <button
                type="button"
                className="yp-quickstop-preview"
                aria-label={name}
                onClick={() => preview(row.place)}
              >
                <PlaceBadge kind={row.place.kind} />
                <span className="yp-quickstop-text">
                  <span className="yp-quickstop-name">{name}</span>
                  {detail && <span className="yp-quickstop-detail">{detail}</span>}
                </span>
                <span className="yp-quickstop-distance">
                  {formatTripDistance(row.distance * scale, text.decimal, mph)}
                </span>
              </button>
              <button
                type="button"
                className={`yp-quickstop-add${isAdded ? ' added' : ''}${isBusy ? ' busy' : ''}`}
                aria-label={
                  isAdded
                    ? (text.destinations.removeStop ?? 'Remove stop')
                    : text.destinations.addStop
                }
                aria-pressed={isAdded}
                disabled={busy !== null}
                onClick={() => toggle(row.place)}
              >
                {isBusy ? <span className="yp-quickstop-spinner" aria-hidden="true" /> : isAdded ? '✓' : '+'}
              </button>
            </div>
          )
        })}
      </div>
    </div>
  )
}

/** 沿路線時逐個問主機停靠增時；同一批清單只問一次（做法同 Destinations）。 */
function useDetourSeconds(rows: Row[], onRoute: boolean): Map<Destination, number> {
  const [result, setResult] = useState<{ key: string; seconds: Map<Destination, number> }>({
    key: '',
    seconds: new Map(),
  })
  const key = onRoute ? rows.map((row) => row.place.node).join(',') : ''

  useEffect(() => {
    if (!key) return
    let stillCurrent = true
    askDetours(rows.map((row) => row.place.node)).then((answers) => {
      if (!stillCurrent) return
      const byPlace = new Map<Destination, number>()
      answers.forEach((addedSeconds, index) => {
        const place = rows[index]?.place
        if (place && addedSeconds !== null && addedSeconds !== undefined) byPlace.set(place, addedSeconds)
      })
      setResult({ key, seconds: byPlace })
    })
    return () => {
      stillCurrent = false
    }
    // key 已代表整批地點；同一批地點的新陣列不應觸發重問。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key])

  return result.key === key ? result.seconds : new Map()
}

/** 遊戲回覆翻譯成玩家看得懂的一句（同 Destinations 的對照）。 */
function answerMessage(answer: RouteAnswer, text: Strings): string {
  const messages: Record<RouteAnswer, string> = {
    done: text.destinations.failed,
    alreadyThere: text.destinations.alreadyThere,
    full: text.destinations.full,
    onJob: text.destinations.onJob,
    unsupported: text.destinations.unsupported,
    noAnswer: text.destinations.noAnswer,
    elevated: text.destinations.elevated,
    noSuchNode: text.destinations.failed,
    unexpected: text.destinations.failed,
  }
  return messages[answer]
}
