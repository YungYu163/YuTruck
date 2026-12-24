import { useEffect, useRef, useState } from 'react'
import { useText } from '../state/text'
import { trafficLightMapState } from './liveMap'
import { useMapData } from './mapData'
import {
  EXPECTED_MAP_BUILDER,
  trafficLightFault,
  trafficLightLoading,
  useTrafficLights,
  type TrafficLightChain,
} from './trafficLights'

/**
 * 紅綠燈顯示自檢（地圖 app 左下角一行）：數據顆數、GeoJSON 來源
 * 是否真載入（isSourceLoaded／來源錯誤事件）、圖層、圖標真像素、
 * 數據 builder 版本逐環核對。正常 pill 顯示數秒後淡出，不常駐
 * 駕駛畫面；故障常駐並寫明哪一環斷了、玩家下一步做甚麼。
 * 地圖查詢持續拋錯超過門檻升級為故障，不永久隱形假裝沒事；
 * 未載入完成只顯示載入中，不報正常（假綠）亦不誤報故障（假紅）。
 * 文案走語言系統選填鍵，中英已譯，其餘語言 fallback 英文。
 */

const FALLBACK = {
  ok: (count: string) => `Traffic lights ${count} · OK`,
  faults: {
    'no-data-file':
      'Traffic lights: no data file in the map — close the game and reopen the companion to rebuild the map',
    'builder-mismatch':
      'Traffic lights: map data is older than this version — close the game and reopen the companion to rebuild the map',
    'load-failed': 'Traffic lights: data file failed to load — reopen the companion; screenshot if it persists',
    empty: 'Traffic lights: data file is empty — close the game and reopen the companion to rebuild the map',
    'no-source': 'Traffic lights: map source not loaded — fully restart the companion',
    'no-layer': 'Traffic lights: map layer missing — fully restart the companion',
    'no-image': 'Traffic lights: icon could not be registered — fully restart the companion',
    'source-error':
      'Traffic lights: map data failed to load into the map — fully restart the companion; screenshot if it persists',
    'map-error': 'Traffic lights: the map is not responding — fully restart the companion; screenshot if it persists',
  } as Record<string, string>,
  builderVersions: (actual: string, expected: string) =>
    `(map data v${actual}, this version needs v${expected} or newer)`,
}

/** 正常 pill 顯示多久後開始淡出（毫秒），淡出後卸載。 */
const OK_SHOW_MS = 5000
const OK_FADE_MS = 800
/** 地圖查詢連續拋錯多久升級為故障（毫秒）：區分樣式載入中與真異常。 */
const MAP_ERROR_AFTER_MS = 12000

export function TrafficLightSelfCheck() {
  const data = useMapData()
  const lights = useTrafficLights()
  const text = useText()
  const [mapState, setMapState] = useState(trafficLightMapState)
  const [okPhase, setOkPhase] = useState<'show' | 'fading' | 'hidden'>('show')
  const errorSince = useRef<number | null>(null)
  const loadingSince = useRef<number | null>(null)
  const [mapError, setMapError] = useState(false)
  const [sourceStuck, setSourceStuck] = useState(false)
  // 地圖建立與圖層載入是異步的：每秒重查，通了便自動轉正常。
  useEffect(() => {
    const timer = window.setInterval(() => {
      const next = trafficLightMapState()
      setMapState(next)
      // 來源／圖層／素材全為 null 代表地圖未建立或查詢拋錯：
      // 短時間是載入中，持續超過門檻是真異常，常駐報故障。
      if (next.source === null && next.layer === null && next.image === null) {
        errorSince.current ??= Date.now()
        if (Date.now() - errorSince.current > MAP_ERROR_AFTER_MS) setMapError(true)
      } else {
        errorSince.current = null
        setMapError(false)
      }
      // 來源存在但久未載入完成、又無錯誤事件：逾時當真異常，
      // 不永久停在「載入中」隱形。
      if (next.sourceLoaded === false && next.source === true) {
        loadingSince.current ??= Date.now()
        if (Date.now() - loadingSince.current > MAP_ERROR_AFTER_MS) setSourceStuck(true)
      } else {
        loadingSince.current = null
        setSourceStuck(false)
      }
    }, 1000)
    return () => window.clearInterval(timer)
  }, [])

  const chain: TrafficLightChain | null = data
    ? {
        listed: data.trafficLights !== null,
        count: lights === undefined ? undefined : lights === null ? null : lights.length,
        builder: data.builder ?? null,
        source: mapState.source,
        layer: mapState.layer,
        image: mapState.image,
        sourceLoaded: mapState.sourceLoaded,
        sourceError: mapState.sourceError || sourceStuck,
        mapError,
      }
    : null
  const fault = chain ? trafficLightFault(chain) : null
  const loading = chain ? trafficLightLoading(chain) : true
  const ok = Boolean(chain) && !fault && !loading

  // 正常 pill：轉正常時顯示數秒淡出；故障或載入中重置，下次
  // 轉正常再顯示一次。故障 pill 不受此計時影響，常駐。
  useEffect(() => {
    if (!ok) {
      setOkPhase('show')
      return
    }
    setOkPhase('show')
    const fade = window.setTimeout(() => setOkPhase('fading'), OK_SHOW_MS)
    const hide = window.setTimeout(() => setOkPhase('hidden'), OK_SHOW_MS + OK_FADE_MS)
    return () => {
      window.clearTimeout(fade)
      window.clearTimeout(hide)
    }
  }, [ok])

  if (!data || !chain) return null
  const words = text.trafficLightCheck ?? FALLBACK
  if (fault) {
    const detail =
      fault === 'builder-mismatch'
        ? ` ${(words.builderVersions ?? FALLBACK.builderVersions)(
            chain.builder === null ? '—' : String(chain.builder),
            String(EXPECTED_MAP_BUILDER),
          )}`
        : ''
    return (
      <div className="yp-tl-check yp-tl-check-fault" role="alert">
        {(words.faults[fault] ?? FALLBACK.faults[fault]) + detail}
      </div>
    )
  }
  // 尚在載入不顯示，免閃爍誤報、亦不假綠。
  if (loading || lights === undefined || lights === null) return null
  if (okPhase === 'hidden') return null
  return (
    <div
      className={okPhase === 'fading' ? 'yp-tl-check yp-tl-check-fading' : 'yp-tl-check'}
      role="status"
    >
      {words.ok(lights.length.toLocaleString(text.locale))}
    </div>
  )
}
