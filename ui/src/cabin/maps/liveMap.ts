// 駕駛室即時地圖（YestPlay 自家實現）
//
// 全頁只有一張地圖實例：儀表板地圖格與地圖 app 共用同一個 DOM 容器與
// WebGL context，畫面切換時只是把容器搬過去，所以開啟即時、鏡頭位置延續。
//
// 鏡頭預設跟隨貨車（車後追隨視角）。在地圖 app 內玩家可拖動瀏覽：
// 拖移／右鍵旋轉離開貨車進入瀏覽，滾輪或縮放鈕在跟隨時只調跟隨距離；
// 按回正鈕或一段時間無操作，鏡頭滑翔回貨車。羅盤點按切北向上俯視。
//
// 本檔負責：地圖建立與搬移、每幀同步（外觀、車庫圖示、TruckersMP 玩家、
// 路線與交通、屋簷遮擋、立體道路／建築、鏡頭、地名、視角保存），以及
// 貼合地形的白色轉彎箭頭繪製。

import maplibregl, { type GeoJSONSource } from 'maplibre-gl'
import 'maplibre-gl/dist/maplibre-gl.css'
import workerUrl from 'maplibre-gl/dist/maplibre-gl-csp-worker.js?url'
import { create as createStore } from 'zustand'

import type { Telemetry } from '../../shared/host'
import type { Appearance } from '../state/appearance'
import { type LiveState, useCabin, useLive } from '../state/store'
import { textScale } from '../state/textSize'

import { type BuildingMeshes, buildingMeshes } from './buildingMeshes'
import { buildingFilter, type Canopy, canopiesOver } from './buildings'
import {
  AUTO_RECENTRE_MS,
  bearingOf,
  blendPose,
  type CameraPose,
  clampZoomOffset,
  damp,
  dampBearing,
  easeInOut,
  FOLLOW_DELAY_MS,
  GLIDE_MS,
  samePose,
  type TruckSample,
  truckAt,
  zoomForSpeed,
  zoomOffsetFor,
} from './camera'
import { displayClock, mapFrameDue } from './frameCap'
import { guidanceOf } from './guidance'
import {
  LANE_GUIDE_AHEAD_M,
  activeLaneGuides,
  alongPolyline,
  cropPolyline,
  laneBandLine,
  laneGuideCoversApproach,
  polylineLength,
} from './laneGuide'
import { labelLines, placeLabels } from './labels'
import { cameraBounds, type MapData } from './mapData'
import { loadView, type SavedView, saveView } from './mapView'
import { NO_ENTRY_ICON, PLACE_ICON_PREFIX, drawNoEntry, drawPlaceIcon, parsePlaceIcon } from './placeIcons'
import { fromLngLat, labelRange, metresBetween, toLngLat } from './projection'
import { type RaisedRoads, raisedRoads } from './raisedRoads'
import {
  approachLine,
  cutRaised,
  headLine,
  heightOnSpan,
  type Heights,
  type Point,
  type Progress,
  progressOf,
  type RaisedLine,
  restLine,
  routeAhead,
  routeHeights,
  routeSpans,
  snapToRoute,
  type Spans,
  turnArrowPath,
} from './route'
import { addSeaProtocol } from './seaTiles'
import {
  BUILDING_FLAT_LAYER,
  BUILDING_LAYER,
  LANE_GUIDE_SOURCE,
  MAP_SOURCE,
  OFFERED_SOURCE,
  PLAYERS_SOURCE,
  ROUTE_HEAD_SOURCE,
  ROUTE_SOURCE,
  SURFACE_SOURCE,
  TRAFFIC_LIGHT_SOURCE,
  TRAFFIC_SOURCE,
  mapStyle,
  paintFor,
  placeImagesFor,
  routeWidth,
} from './style'
import { corridorOf, type TrafficStretch, trafficAlong } from './traffic'
import {
  loadTrafficLights,
  newRouteLightStability,
  resetRouteLightStability,
  routeTrafficLights,
  stabilizeRouteLights,
  type RouteLightStability,
  type TrafficLight,
} from './trafficLights'
import { setMapView, setRouteAhead, useTruckersMp } from './truckersmp'
import { type Area, type OtherPlayer, trackAt } from './truckersmpFeed'

// MapLibre worker 必須用獨立檔案：Vite 預打包後，內嵌在主 bundle 的
// worker 起不來。
maplibregl.setWorkerUrl(workerUrl)

// ---------------------------------------------------------------------------
// 常數（分組：鏡頭／地名／互動／同步節奏）
// ---------------------------------------------------------------------------

/** 追隨視角傾角（度）。 */
const CHASE_TILT_DEG = 52
/** 貨車在畫面高度的位置比例（偏下，留前方路面入鏡）。 */
const TRUCK_SCREEN_SHARE = 0.66
/** 鏡頭方位跟隨的阻尼時間常數（毫秒）：夠穩又跟得上轉彎。 */
const HEADING_DAMP_MS = 450
/** 鏡頭縮放跟隨的阻尼時間常數（毫秒）。 */
const ZOOM_DAMP_MS = 1500
/** 保留的貨車位置樣本數（鏡頭插值用）。 */
const TRACK_BUFFER_SIZE = 8
const ZOOM_FLOOR = 9
const ZOOM_CEILING = 19.5
/** 滾輪每格（120 單位）對應的縮放級數。 */
const WHEEL_STEP_ZOOM = 0.5

/** 地名字號（像素）：主名與副名，實際再乘玩家文字大小；光暈與間距同為像素。 */
const PLACE_NAME_PX = 26
const PLACE_SUBNAME_PX = 20
const PLACE_NAME_HALO_PX = 4
const PLACE_NAME_GAP_PX = 16
/** 玩家文字大小對地名大小的縮放。 */
const currentNameScale = () => textScale(useCabin.getState().textSize)
/** 文字大小停定多久（毫秒）地名才跟隨重測（拖滑桿途中不逐格重排）。 */
const TEXT_SCALE_SETTLE_MS = 350
/** 取消訂閱駕駛室設定（開發熱更新時舊模組要放手，store 比模組長命）。 */
let unsubscribeCabin: (() => void) | undefined

/** 貨車沿路線移動多少米才重畫路線頭段。 */
const ROUTE_HEAD_REDRAW_M = 0.5
/** 視角保存的檢查間隔（毫秒）。 */
const VIEW_SAVE_CHECK_MS = 500
/** 屋簷（加油站頂等）遮擋檢查間隔（毫秒）。 */
const CANOPY_CHECK_MS = 400

/** TruckersMP：可見範圍回報間隔與其他玩家重畫間隔（毫秒）。 */
const VIEW_REPORT_MS = 500
const PLAYERS_REDRAW_MS = 33
/** 遠處玩家按 feed 時鐘延後多少秒繪製：只在已給位置之間滑動，永不猜測
 * 前方（猜測會來回抖）。feed 每 3 秒讀一次、最新位置可舊至 3 秒、feed
 * 本身滯後一兩秒，5 秒可保證前方永遠有一個位置可滑向。 */
const PLAYERS_LAG_S = 5
/** 可見範圍回報時，中心四周最多取多少米（傾斜視角望到地平線，要封頂）。 */
const VIEW_REACH_M = 20000
/** 路線前方多少米（約 20 分鐘車程）顯示交通狀況。 */
const TRAFFIC_LOOKAHEAD_M = 25000
/** 路線前方走廊重算間隔（毫秒）。 */
const AHEAD_RECOMPUTE_MS = 2000

/** 貨車離立體路面高度多少米內仍算在該路面上（須小於下層道路落差）。 */
const SURFACE_TOLERANCE_M = 3
/** 貨車標記升上／降下立體路面的平滑時間（毫秒）。 */
const TRUCK_LIFT_MS = 200

/** 點按候選路線的容差（像素，線兩側各一指寬）。 */
const OFFERED_TAP_PX = 16
/** 候選路線的圖層 id（style.ts 定義，次序即查詢次序）。 */
const OFFERED_LAYER_IDS = ['offered-picked', 'offered-picked-casing', 'offered', 'offered-casing']

// ---------------------------------------------------------------------------
// 狀態型別
// ---------------------------------------------------------------------------

type CameraMode = 'follow' | 'browse' | 'return'

/** 已繪製路線的快取：來源路線、分段、已畫到哪、高度資料。 */
interface DrawnRoute {
  sourceRoute: LiveState['route']
  segments: Spans
  /** 餘段已畫到哪一段之後（null：未畫）。 */
  restDrawnAfter: number | null
  /** 頭段上次從哪個位置畫起（null：未畫）。 */
  headDrawnFrom: Point | null
  /** 各點繪製高度、對應立體道路磚塊版本、以及平／立體分段。 */
  pointHeights: Heights
  heightsTileStamp: number | null
  restRaisedLines: RaisedLine[]
  headRaisedLines: RaisedLine[]
}

interface PlaceNameEntry {
  marker: maplibregl.Marker
  at: [number, number]
  width: number
  height: number
}

/** 一張即時地圖的全部運行狀態。 */
interface MapSession {
  mapData: MapData
  glMap: maplibregl.Map
  /** 地圖自己的容器，在顯示它的畫面之間搬移。 */
  containerEl: HTMLDivElement
  truckMarker: maplibregl.Marker
  /** 立體道路層（地圖有立體資料時），與貨車標記目前的抬升高度（米）。 */
  raisedRoadLayer: RaisedRoads | null
  /** 立體建築層（地圖有建築網格時）。 */
  buildingMeshLayer: BuildingMeshes | null
  truckLiftM: number
  /** 路線終點旗標。 */
  finishMarker: maplibregl.Marker
  /** 白箭頭上次顯示的內容鍵（''：無），停車時不重畫；及上次線寬縮放。 */
  arrowKeyShown: string
  /** 行車線高亮上次顯示的內容鍵（''：無），停車時不重畫。 */
  laneGuideKeyShown: string
  /** 綠帶上次實際產出的 features 是否非空（箭頭退場看真可見）。 */
  laneGuideVisible: boolean
  /** 箭頭退場的縮放遲滯狀態（zoom 14 附近不閃切）。 */
  laneArrowStandDown: boolean
  arrowZoomShown: number
  drawnRoute: DrawnRoute | null
  /** 本幀貨車在路線上的進度（null：無路線）。 */
  routeProgress: Progress | null
  /** 紅綠燈位置清單（載入完成才有；null 未載入／無數據）。 */
  routeLights: TrafficLight[] | null
  /** 沿途紅綠燈上次顯示鍵與時間（節流重算，停車時不重畫）。 */
  routeLightsKey: string
  routeLightsAt: number
  /** 沿途紅綠燈顯示穩定狀態（新燈連續確認、消失保留吸收進度抖動）。 */
  routeLightStability: RouteLightStability
  /** 上次路線身份（換路線／取消路線時清空穩定狀態）。 */
  routeLightRoute: LiveState['route']
  /** 紅綠燈數據載入失敗後的下次重試時刻（0：不需重試）。 */
  routeLightsRetryAt: number
  /** 貨車正下方屋簷的隱藏鍵（id 串接）與上次檢查時間。 */
  canopyState: { hiddenKey: string; checkedAt: number }
  /** 地名標記，重要性由高至低，連螢幕尺寸。 */
  placeNames: PlaceNameEntry[]
  /** 畫面想要的外觀與地圖已塗上的外觀（重塗前兩者不同）。 */
  wantedAppearance: Appearance
  paintedAppearance: Appearance
  /** 地點圖示已套用的自有車庫城市鍵（null：未套用）。 */
  garagesKeyShown: string | null
  /** TruckersMP：上次畫了多少玩家、何時畫、可見範圍何時回報。 */
  playersDrawnCount: number
  playersDrawnAt: number
  viewReportedAt: number
  /** TruckersMP 行駛中：路線前方走廊、何時算、已顯示的沿線車輛讀數。 */
  aheadLine: Point[] | null
  aheadComputedAt: number
  aheadTrafficShown: readonly OtherPlayer[] | null
  /** 跟隨鏡頭阻尼後的方位與縮放。 */
  dampedCamera: { bearing: number; zoom: number } | null
  cameraMode: CameraMode
  /** 目前顯示畫面是否容許玩家移動地圖（地圖 app 可以，儀表板不可以）。 */
  canInteract: boolean
  /** 滑鼠鍵按住中：可能正要拖動，鏡頭移動會取消拖動，須暫停。 */
  pointerDown: boolean
  /** 玩家上次觸碰地圖的時間（毫秒）。 */
  lastTouchedAt: number
  /** 顯示出發前候選路線中：地圖停在候選上，不自動回貨車。 */
  showingOffered: boolean
  /** 點按候選路線時的回呼（null：無候選）。 */
  onOfferedPick: ((index: number) => void) | null
  /** 玩家把跟隨鏡頭調離速度縮放的偏移量。 */
  followZoomOffset: number
  /** 瀏覽開始時的縮放：結束時不同即玩家自選，予以保留。 */
  browseStartZoom: number
  /** 滑翔回貨車：起點姿態、起點頂部留白、開始時間。 */
  returnGlide: { startPose: CameraPose; startTopPadding: number; startedAt: number } | null
  /** 北向上俯視跟隨（點羅盤），而非車後追隨；回正箭頭切回追隨。 */
  northUpMode: boolean
  /** 地名上次為哪個視角排版（null：要重排）。 */
  labelsPlacedKey: string | null
  /** 上次保存的視角鍵與檢查時間（mapView.ts）。 */
  savedViewKey: string
  savedViewCheckedAt: number
}

// ---------------------------------------------------------------------------
// 對外狀態：瀏覽中旗標、方位訂閱
// ---------------------------------------------------------------------------

/** 地圖是否瀏覽中（離開貨車）：地圖 app 據此顯示回正鈕。 */
export const useMapBrowsing = createStore<{ browsing: boolean }>()(() => ({ browsing: false }))

/** 訂閱地圖方位者（羅盤），每次轉動通知。 */
const bearingSubscribers = new Set<(bearing: number) => void>()

function broadcastBearing(bearing: number) {
  for (const subscriber of bearingSubscribers) subscriber(bearing)
}

/** 跟隨地圖方位（由北順時針度數）：即時告知一次，之後每次轉動告知。
 * 回傳取消訂閱函數。 */
export function followBearing(listener: (bearing: number) => void): () => void {
  bearingSubscribers.add(listener)
  listener(session?.glMap.getBearing() ?? 0)
  return () => bearingSubscribers.delete(listener)
}

// ---------------------------------------------------------------------------
// 模組級單例與貨車軌跡
// ---------------------------------------------------------------------------

let session: MapSession | null = null

/** 貨車近期位置樣本，由第一張地圖起持續收集，鏡頭永不冷啟動。 */
const truckTrack: TruckSample[] = []
let trackStarted = false

function startTruckTracking() {
  if (trackStarted) return
  trackStarted = true
  const record = (telemetry: Telemetry) => {
    truckTrack.push({
      time: performance.now(),
      x: telemetry.x,
      y: telemetry.y,
      z: telemetry.z,
      heading: telemetry.heading,
      speed: telemetry.speed,
    })
    if (truckTrack.length > TRACK_BUFFER_SIZE) truckTrack.shift()
  }
  // 先補目前位置：host 只在遙測變化時推送，停車後可能長時間無新資料。
  const current = useLive.getState().telemetry
  if (current) record(current)
  useLive.subscribe((state, previous) => {
    if (state.telemetry && state.telemetry !== previous.telemetry) record(state.telemetry)
  })
}

// ---------------------------------------------------------------------------
// 小型共用 helper
// ---------------------------------------------------------------------------

/** 路線來源的 GeoJSON 資料型別。 */
type RouteSourceData = Parameters<GeoJSONSource['setData']>[0]

const EMPTY_LINE_DATA: RouteSourceData = { type: 'FeatureCollection', features: [] }

/** 遊戲座標折線轉經緯度折線。 */
function lngLatLine(line: Point[]): [number, number][] {
  return line.map(([x, z]) => toLngLat(x, z))
}

/** 多段折線組成一個 MultiLineString 資料（無段則空集合）。 */
function multiLineData(lines: Point[][]): RouteSourceData {
  if (lines.length === 0) return EMPTY_LINE_DATA
  return {
    type: 'Feature',
    properties: {},
    geometry: { type: 'MultiLineString', coordinates: lines.map(lngLatLine) },
  }
}

/** 一段折線組成一個 LineString feature，附自訂屬性。 */
function lineFeature(line: Point[], properties: Record<string, unknown>) {
  return {
    type: 'Feature' as const,
    properties,
    geometry: { type: 'LineString' as const, coordinates: lngLatLine(line) },
  }
}

/** 地圖目前姿態（中心／縮放／方位／傾角）。 */
function currentPose(glMap: maplibregl.Map): CameraPose {
  return {
    center: glMap.getCenter().toArray() as [number, number],
    zoom: glMap.getZoom(),
    bearing: glMap.getBearing(),
    pitch: glMap.getPitch(),
  }
}

/** 羅盤方位（度）的地面單位向量（x 東、z 南）。 */
function headingVector(bearing: number): Point {
  const radians = (bearing * Math.PI) / 180
  return [Math.sin(radians), -Math.cos(radians)]
}

/** 內嵌 SVG 的標記（貨車箭頭／終點旗）。 */
function svgMarker(className: string, svg: string, rotationAlignment: 'map' | 'viewport'): maplibregl.Marker {
  const element = document.createElement('div')
  element.className = className
  element.innerHTML = svg
  return new maplibregl.Marker({ element, pitchAlignment: 'viewport', rotationAlignment })
}

// ---------------------------------------------------------------------------
// 建立地圖
// ---------------------------------------------------------------------------

function buildSession(mapData: MapData, appearance: Appearance): MapSession {
  const containerEl = document.createElement('div')
  containerEl.className = 'road-map'
  addSeaProtocol(maplibregl)
  const glMap = new maplibregl.Map({
    container: containerEl,
    style: mapStyle(appearance, mapData),
    center: mapData.centre,
    zoom: 15,
    pitch: CHASE_TILT_DEG,
    maxPitch: 70,
    minZoom: ZOOM_FLOOR,
    maxZoom: ZOOM_CEILING,
    maxBounds: cameraBounds(mapData),
    // 手勢只在可移動地圖的畫面開啟（applyInteractivity）。
    interactive: false,
    // 右鍵旋轉時保持傾角。
    pitchWithRotate: false,
    attributionControl: false,
    fadeDuration: 0,
    canvasContextAttributes: { antialias: true },
  })

  // 地名：按人口重要性排序，入鏡且不與更重要地名重疊才顯示（placePlaceNames）。
  // 每個地名兩行：玩家語言名，若原名屬另一文字系統則副行顯示原名（labelLines）。
  const measureContext = document.createElement('canvas').getContext('2d')
  const fontFamily = getComputedStyle(document.body).fontFamily
  const fontFor = (size: number) => `600 ${size}px ${fontFamily}`
  const textWidthPx = (text: string, size: number) => {
    if (!measureContext) return text.length * size * 0.6
    measureContext.font = fontFor(size)
    return measureContext.measureText(text).width
  }
  const nameLines = [...mapData.labels]
    .sort((a, b) => b.population - a.population)
    .map((label) => ({ label, ...labelLines(label.name, label.localized) }))
  const measureName = ({ first, second }: { first: string; second: string | null }) => {
    const [size, secondSize] = [PLACE_NAME_PX * currentNameScale(), PLACE_SUBNAME_PX * currentNameScale()]
    return {
      width: Math.max(textWidthPx(first, size), second ? textWidthPx(second, secondSize) : 0) + PLACE_NAME_HALO_PX * 2,
      height: (size + (second ? secondSize : 0)) * 1.2 + PLACE_NAME_HALO_PX * 2,
    }
  }
  const placeNames: PlaceNameEntry[] = nameLines.map(({ label, first, second }) => {
    const element = document.createElement('div')
    element.className = `map-label map-label-${label.kind}`
    const addLine = (text: string, className: string) => {
      const span = document.createElement('span')
      span.className = className
      span.textContent = text
      element.append(span)
    }
    addLine(first, 'map-label-first')
    if (second) addLine(second, 'map-label-second')
    const marker = new maplibregl.Marker({ element, pitchAlignment: 'viewport', rotationAlignment: 'viewport' })
    return { marker: marker.setLngLat(label.at), at: label.at, ...measureName({ first, second }) }
  })
  // 所有地名字體載入後重測：其他文字系統的字體要到頁面首次需要才載入，
  // 此前尺寸是後備字體的。
  const allNameText = nameLines.map(({ first, second }) => `${first} ${second ?? ''}`).join(' ')
  Promise.all([
    document.fonts.load(fontFor(PLACE_NAME_PX), allNameText),
    document.fonts.load(fontFor(PLACE_SUBNAME_PX), allNameText),
  ])
    .then(() => {
      nameLines.forEach((line, index) => Object.assign(placeNames[index], measureName(line)))
      created.labelsPlacedKey = null
    })
    .catch(() => {})

  const truckMarker = svgMarker(
    'map-puck',
    '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 4.5 18 19l-6-3.2L6 19Z" fill="currentColor"/></svg>',
    'map',
  )
  const finishMarker = svgMarker(
    'map-destination',
    '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6.5 21V4.2c3.6-1.9 6.6 1.6 11 0v8.6c-4.4 1.6-7.4-1.9-11 0" fill="currentColor" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round"/></svg>',
    'viewport',
  )

  const raisedRoadLayer = mapData.raised ? raisedRoads(glMap, mapData.raised, () => created.paintedAppearance) : null
  raisedRoadLayer?.setShown(useCabin.getState().mapRoads)
  const buildingMeshLayer = mapData.meshes
    ? buildingMeshes(glMap, mapData.meshes, () => created.paintedAppearance)
    : null
  buildingMeshLayer?.setShown(useCabin.getState().mapBuildings)

  const created: MapSession = {
    mapData,
    glMap,
    containerEl,
    raisedRoadLayer,
    buildingMeshLayer,
    truckLiftM: 0,
    truckMarker,
    finishMarker,
    arrowKeyShown: '',
    laneGuideKeyShown: '',
    laneGuideVisible: false,
    laneArrowStandDown: false,
    arrowZoomShown: -1,
    drawnRoute: null,
    routeProgress: null,
    routeLights: null,
    routeLightsKey: '\0',
    routeLightsAt: 0,
    routeLightStability: newRouteLightStability(),
    routeLightRoute: null,
    routeLightsRetryAt: 0,
    canopyState: { hiddenKey: '', checkedAt: -Infinity },
    placeNames,
    wantedAppearance: appearance,
    paintedAppearance: appearance,
    garagesKeyShown: null,
    playersDrawnCount: 0,
    playersDrawnAt: 0,
    viewReportedAt: 0,
    aheadLine: null,
    aheadComputedAt: 0,
    aheadTrafficShown: null,
    dampedCamera: null,
    cameraMode: 'follow',
    canInteract: false,
    pointerDown: false,
    lastTouchedAt: 0,
    showingOffered: false,
    onOfferedPick: null,
    followZoomOffset: 0,
    browseStartZoom: 0,
    returnGlide: null,
    northUpMode: false,
    labelsPlacedKey: null,
    savedViewKey: '',
    savedViewCheckedAt: 0,
  }

  // 沿途紅綠燈數據：與右側距離膠囊共用同一載入快取。載入失敗不
  // 一次定生死：排程重試（updateRouteTrafficLights 到期再載），
  // 免地圖準備未就緒時載入失敗、整個 session 都沒有燈。
  if (mapData.trafficLights) {
    void loadTrafficLights(mapData.trafficLights).then((lights) => {
      created.routeLights = lights
      created.routeLightsKey = '\0'
      if (lights === null) created.routeLightsRetryAt = performance.now() + ROUTE_LIGHT_RETRY_MS
    })
  }
  // 地點圖示在地圖首次需要時才繪製（placeIcons.ts），字體就緒後再繪一次。
  glMap.on('styleimagemissing', ({ id }: { id: string }) => {
    const pixelRatio = window.devicePixelRatio || 1
    if (id === NO_ENTRY_ICON && !glMap.hasImage(id)) {
      glMap.addImage(id, drawNoEntry(pixelRatio), { pixelRatio })
      return
    }
    if (id.startsWith(ROUTE_LIGHT_BADGE_PREFIX) && !glMap.hasImage(id)) {
      const pixelRatio = window.devicePixelRatio || 1
      glMap.addImage(id, drawRouteLightBadge(id.slice(ROUTE_LIGHT_BADGE_PREFIX.length), pixelRatio), { pixelRatio })
      return
    }
    const icon = parsePlaceIcon(id)
    if (!icon || glMap.hasImage(id)) return
    glMap.addImage(
      id,
      drawPlaceIcon(icon.kind, icon.name, created.paintedAppearance, pixelRatio, fontFamily, currentNameScale()),
      { pixelRatio },
    )
  })
  // 紅綠燈 GeoJSON 來源載入錯誤：記下供自檢判定（與「未載入
  // 完成」分開，錯誤是真異常）；來源載入完成即清除。
  trafficLightSourceError = false
  glMap.on('error', (event: { sourceId?: string }) => {
    if (event.sourceId === TRAFFIC_LIGHT_SOURCE) trafficLightSourceError = true
  })
  glMap.on('sourcedata', (event: { sourceId?: string; isSourceLoaded?: boolean }) => {
    if (event.sourceId === TRAFFIC_LIGHT_SOURCE && event.isSourceLoaded) trafficLightSourceError = false
  })
  document.fonts.ready.then(() => refreshPlaceIcons(created)).catch(() => {})

  // 駕駛室設定變化：立體建築／道路開關即時套用；文字大小停定後地名重測、
  // 地點圖示放棄舊圖，待磚塊重新排版時按新尺寸逐個重繪（styleimagemissing）。
  // 一次全重繪（每個約 2 毫秒、地圖記住所有顯示過的地點）會令駕駛室卡頓一秒。
  let textResizeTimer: ReturnType<typeof setTimeout> | undefined
  unsubscribeCabin?.()
  unsubscribeCabin = useCabin.subscribe((state, before) => {
    if (state.mapBuildings !== before.mapBuildings) {
      applyBuildingVisibility(glMap)
      buildingMeshLayer?.setShown(state.mapBuildings)
    }
    if (state.mapRoads !== before.mapRoads) raisedRoadLayer?.setShown(state.mapRoads)
    if (state.textSize === before.textSize) return
    clearTimeout(textResizeTimer)
    textResizeTimer = setTimeout(() => {
      nameLines.forEach((line, index) => Object.assign(placeNames[index], measureName(line)))
      created.labelsPlacedKey = null
      for (const id of glMap.listImages()) {
        if (parsePlaceIcon(id)?.name) glMap.removeImage(id)
      }
    }, TEXT_SCALE_SETTLE_MS)
  })
  glMap.once('style.load', () => applyBuildingVisibility(glMap))
  wirePointerInput(created)
  restoreSavedView(created)
  return created
}

/** 建築立體／平面顯示按玩家設定（同伴程式地圖頁開關）。 */
function applyBuildingVisibility(glMap: maplibregl.Map) {
  if (!glMap.getLayer(BUILDING_LAYER) || !glMap.getLayer(BUILDING_FLAT_LAYER)) return
  const raised = useCabin.getState().mapBuildings
  glMap.setLayoutProperty(BUILDING_LAYER, 'visibility', raised ? 'visible' : 'none')
  glMap.setLayoutProperty(BUILDING_FLAT_LAYER, 'visibility', raised ? 'none' : 'visible')
}

/** 地點圖示按目前外觀（名稱顏色）與字體重繪。 */
function refreshPlaceIcons({ glMap, paintedAppearance }: MapSession) {
  const pixelRatio = window.devicePixelRatio || 1
  const fontFamily = getComputedStyle(document.body).fontFamily
  for (const id of glMap.listImages()) {
    const icon = parsePlaceIcon(id)
    if (icon?.name) {
      glMap.updateImage(
        id,
        drawPlaceIcon(icon.kind, icon.name, paintedAppearance, pixelRatio, fontFamily, currentNameScale()),
      )
    }
  }
}

// ---------------------------------------------------------------------------
// 視角保存與還原
// ---------------------------------------------------------------------------

/** 還原玩家上次離開地圖的視角（熱更新／重載／重啟）：跟隨縮放偏移，及
 * 瀏覽位置（連同完整的自動回正等待時間）。 */
function restoreSavedView(target: MapSession) {
  const saved = loadView()
  if (!saved) return
  target.followZoomOffset = clampZoomOffset(saved.zoomOffset)
  if (saved.browse) {
    const { center, zoom, bearing, pitch, from } = saved.browse
    target.glMap.jumpTo({ center, zoom, bearing, pitch })
    enterBrowse(target)
    target.browseStartZoom = from
  }
  target.savedViewKey = JSON.stringify(snapshotView(target))
}

/** 視角有變時定期保存。 */
function maybeSaveView(target: MapSession, now: number) {
  if (now - target.savedViewCheckedAt < VIEW_SAVE_CHECK_MS) return
  target.savedViewCheckedAt = now
  const view = JSON.stringify(snapshotView(target))
  if (view === target.savedViewKey) return
  target.savedViewKey = view
  saveView(JSON.parse(view) as SavedView)
}

function snapshotView({ glMap, cameraMode, followZoomOffset, browseStartZoom }: MapSession): SavedView {
  const browse =
    cameraMode === 'browse'
      ? {
          center: glMap.getCenter().toArray() as [number, number],
          zoom: glMap.getZoom(),
          bearing: glMap.getBearing(),
          pitch: glMap.getPitch(),
          from: browseStartZoom,
        }
      : null
  return { zoomOffset: followZoomOffset, browse }
}

// ---------------------------------------------------------------------------
// 玩家操作：拖動／旋轉／點按／滾輪，及瀏覽—跟隨切換
// ---------------------------------------------------------------------------

function wirePointerInput(target: MapSession) {
  const { glMap } = target
  const canvas = glMap.getCanvasContainer()
  canvas.addEventListener('mousedown', () => {
    if (!target.canInteract) return
    target.pointerDown = true
    target.lastTouchedAt = performance.now()
  })
  window.addEventListener('mouseup', () => {
    target.pointerDown = false
  })
  // 拖動或旋轉即離開貨車進入瀏覽。
  const leaveTruck = (event: { originalEvent?: unknown }) => {
    if (event.originalEvent && target.canInteract) enterBrowse(target)
  }
  glMap.on('dragstart', leaveTruck)
  glMap.on('rotatestart', leaveTruck)
  // 羅盤（MapControls.tsx）隨地圖轉動。
  glMap.on('rotate', () => broadcastBearing(glMap.getBearing()))
  // 點按候選路線（Directions）：與點卡片該行同效。
  glMap.on('click', (event) => {
    if (target.canInteract && target.onOfferedPick) handleOfferedTap(target, event.point, target.onOfferedPick)
  })
  glMap.on('move', (event) => {
    if (event.originalEvent) target.lastTouchedAt = performance.now()
  })
  // 跟隨時滾輪：拉近／推遠仍跟隨；瀏覽時由 MapLibre 自己縮放。
  canvas.addEventListener(
    'wheel',
    (event) => {
      if (!target.canInteract) return
      target.lastTouchedAt = performance.now()
      if (target.cameraMode !== 'browse') {
        target.followZoomOffset = clampZoomOffset(target.followZoomOffset - (event.deltaY / 120) * WHEEL_STEP_ZOOM)
      }
    },
    { passive: true },
  )
}

function enterBrowse(target: MapSession) {
  // 由此刻量起（滑翔中途被打斷可能已改變縮放，那不是玩家選擇）。
  target.browseStartZoom = target.glMap.getZoom()
  target.cameraMode = 'browse'
  target.returnGlide = null
  target.lastTouchedAt = performance.now()
  // 瀏覽時滾輪圍繞游標縮放，如一般桌面地圖。
  target.glMap.scrollZoom.enable()
  useMapBrowsing.setState({ browsing: true })
}

function enterFollow(target: MapSession) {
  target.cameraMode = 'follow'
  target.returnGlide = null
  target.glMap.scrollZoom.disable()
  // 北向上時回正箭頭保留：它負責切回追隨視角。
  useMapBrowsing.setState({ browsing: target.northUpMode })
}

/** 按顯示畫面切換手勢：地圖 app 可移動，儀表板不可。 */
function applyInteractivity(target: MapSession, interactive: boolean) {
  target.canInteract = interactive
  const { glMap } = target
  for (const handler of [glMap.dragPan, glMap.dragRotate]) {
    if (interactive) handler.enable()
    else handler.disable()
  }
  if (!interactive) {
    target.pointerDown = false
    enterFollow(target)
    // 直接貼上貨車，不由舊鏡頭位置緩入。
    target.dampedCamera = null
  }
}

// ---------------------------------------------------------------------------
// 每幀同步：外觀與自有車庫（樣式未載入完則下幀重試）
// ---------------------------------------------------------------------------

/** 把地圖重塗至想要的外觀（未塗才做）。逐幀呼叫：樣式本身未載入完時
 * MapLibre 拒絕改 paint，下幀再試。（其「樣式已載入」檢查還等所有磚塊，
 * 行駛中永不安定，期間的切換曾因此遺失。） */
function applyAppearance(target: MapSession) {
  if (target.paintedAppearance === target.wantedAppearance) return
  try {
    const hasSurface = Boolean(target.glMap.getSource(SURFACE_SOURCE))
    for (const { layer, property, value } of paintFor(target.wantedAppearance, hasSurface)) {
      target.glMap.setPaintProperty(layer, property, value)
    }
    target.paintedAppearance = target.wantedAppearance
    // 地名顏色跟隨外觀。
    refreshPlaceIcons(target)
  } catch {
    // 樣式仍在載入。
  }
}

/** 自有車庫城市在地點圖示上標示為玩家的（host 由存檔讀取），有變才套用；
 * 與外觀同理，樣式載入前逐幀重試。 */
function applyOwnedGarages(target: MapSession) {
  const owned = useLive.getState().ownedGarages
  const key = owned.join(',')
  if (target.garagesKeyShown === key) return
  try {
    for (const { layer, value } of placeImagesFor(owned)) {
      target.glMap.setLayoutProperty(layer, 'icon-image', value)
    }
    target.garagesKeyShown = key
  } catch {
    // 樣式仍在載入。
  }
}

// ---------------------------------------------------------------------------
// TruckersMP：其他玩家與路線交通
// ---------------------------------------------------------------------------

/** 目前顯示範圍（遊戲 x／z 座標），中心四周最多 VIEW_REACH_M。 */
function visibleGameArea(glMap: maplibregl.Map): Area {
  const bounds = glMap.getBounds()
  const [x0, z0] = fromLngLat(bounds.getWest(), bounds.getNorth())
  const [x1, z1] = fromLngLat(bounds.getEast(), bounds.getSouth())
  const [cx, cz] = fromLngLat(glMap.getCenter().lng, glMap.getCenter().lat)
  return [
    Math.max(Math.min(x0, x1), cx - VIEW_REACH_M),
    Math.max(Math.min(z0, z1), cz - VIEW_REACH_M),
    Math.min(Math.max(x0, x1), cx + VIEW_REACH_M),
    Math.min(Math.max(z0, z1), cz + VIEW_REACH_M),
  ]
}

/** 平滑繪製 TruckersMP 其他玩家：身邊的用 SDK 即時位置（插件給的，如遊戲
 * 本身所畫）；其餘按 feed 時鐘延後 PLAYERS_LAG_S 秒，在 feed 給的位置之間
 * 滑動。同時把顯示範圍告訴讀取器（無畫面顯示時告訴它不用讀）。 */
function drawOtherPlayers(target: MapSession, now: number) {
  if (now - target.viewReportedAt >= VIEW_REPORT_MS) {
    target.viewReportedAt = now
    setMapView(hostStack.length > 0 ? visibleGameArea(target.glMap) : null)
  }
  const { tracks, clock } = useTruckersMp.getState()
  const around = useLive.getState().nearby?.players ?? []
  if (hostStack.length === 0 || now - target.playersDrawnAt < PLAYERS_REDRAW_MS) return
  // 無可畫、亦未畫過：無事可做。
  if (tracks.size === 0 && around.length === 0 && target.playersDrawnCount === 0) return
  const source = target.glMap.getSource<GeoJSONSource>(PLAYERS_SOURCE)
  // 樣式仍在載入：下幀再畫。
  if (!source) return
  target.playersDrawnAt = now
  const pointFeature = (x: number, z: number) => ({
    type: 'Feature' as const,
    properties: {},
    geometry: { type: 'Point' as const, coordinates: toLngLat(x, z) },
  })
  // 身邊玩家按 SDK 位置畫，feed 對他們的位置略去，避免重複。
  const closeIds = new Set(around.map(([id]) => id))
  const feedTime = now / 1000 + (clock ?? 0) - PLAYERS_LAG_S
  const features = [
    ...around.map(([, x, z]) => pointFeature(x, z)),
    ...[...tracks]
      .filter(([id]) => !closeIds.has(id))
      .map(([, samples]) => pointFeature(...trackAt(samples, feedTime))),
  ]
  target.playersDrawnCount = features.length
  source.setData({ type: 'FeatureCollection', features })
}

/** TruckersMP 行駛路線中：路線前方交通狀況疊在藍線上（沿線車輛由
 * truckersmp.ts 讀走廊）。顯示候選路線期間改顯示候選的交通（Destinations.tsx）。 */
function updateRouteTraffic(target: MapSession, now: number) {
  if (target.showingOffered) return
  const drawn = target.drawnRoute
  const progress = target.routeProgress
  if (!useLive.getState().truckersmp || !drawn?.sourceRoute || !progress) {
    if (target.aheadLine) {
      target.aheadLine = null
      target.aheadTrafficShown = null
      setRouteAhead(null)
      showTraffic([])
    }
    return
  }
  if (!target.aheadLine || now - target.aheadComputedAt >= AHEAD_RECOMPUTE_MS) {
    target.aheadComputedAt = now
    target.aheadLine = routeAhead(drawn.segments, progress.span, TRAFFIC_LOOKAHEAD_M)
    target.aheadTrafficShown = null
    setRouteAhead(corridorOf(target.aheadLine))
  }
  const { aheadAlong } = useTruckersMp.getState()
  if (aheadAlong !== target.aheadTrafficShown) {
    target.aheadTrafficShown = aheadAlong
    showTraffic(trafficAlong(target.aheadLine, aheadAlong))
  }
}

/** 沿途紅綠燈距離徽章圖像前綴（image id 尾段即距離文字）。 */
const ROUTE_LIGHT_BADGE_PREFIX = 'route-light-badge-'
/** 徽章離路線側向距離（地面米）：引線長度，夠離開藍線又不遠。 */
const ROUTE_LIGHT_BADGE_OFFSET_M = 32
/** 沿途紅綠燈重算節流（毫秒）。 */
const ROUTE_LIGHT_UPDATE_MS = 200
/** 紅綠燈數據載入失敗重試間隔（毫秒）。 */
const ROUTE_LIGHT_RETRY_MS = 5000

/** 距離徽章文字：千米內取整至 5 米，其上用公里一位小數。 */
function routeLightLabel(distance: number): string {
  if (distance < 1000) return `${Math.max(0, Math.round(distance / 5) * 5)} m`
  return `${(distance / 1000).toFixed(1)} km`
}

/** 距離徽章像素：深色圓角牌＋白色粗字，車機小屏幕可讀。 */
function drawRouteLightBadge(label: string, pixelRatio: number): { width: number; height: number; data: Uint8Array } {
  const width = 176
  const height = 64
  const canvas = document.createElement('canvas')
  canvas.width = Math.ceil(width * pixelRatio)
  canvas.height = Math.ceil(height * pixelRatio)
  const pen = canvas.getContext('2d')
  if (!pen) return { width: canvas.width, height: canvas.height, data: new Uint8Array(canvas.width * canvas.height * 4) }
  pen.scale(pixelRatio, pixelRatio)
  pen.fillStyle = '#20262a'
  pen.beginPath()
  pen.roundRect(2, 2, width - 4, height - 4, 18)
  pen.fill()
  pen.strokeStyle = 'rgba(255,255,255,0.85)'
  pen.lineWidth = 3
  pen.stroke()
  pen.fillStyle = '#fff'
  pen.font = `700 36px ${getComputedStyle(document.body).fontFamily}`
  pen.textAlign = 'center'
  pen.textBaseline = 'middle'
  pen.fillText(label, width / 2, height / 2 + 1)
  const pixels = pen.getImageData(0, 0, canvas.width, canvas.height)
  return { width: canvas.width, height: canvas.height, data: new Uint8Array(pixels.data.buffer) }
}

/**
 * 沿途紅綠燈（高德式，Yu 2026-12-24 拍板）：只畫導航路線前方最近
 * 3 顆，膠囊釘在路線穿過停車線處，引線連側邊距離徽章；無路線、
 * 無進度或無數據時清空來源，一顆都不顯示。不做倒數、不假造燈色，
 * 徽章只放沿路線距離。
 */
function updateRouteTrafficLights(target: MapSession, now: number) {
  if (now - target.routeLightsAt < ROUTE_LIGHT_UPDATE_MS) return
  const source = target.glMap.getSource<GeoJSONSource>(TRAFFIC_LIGHT_SOURCE)
  if (!source) return
  // 數據載入曾失敗：到期重試，成功後燈自然出現，不需重開地圖。
  if (target.routeLights === null && target.routeLightsRetryAt > 0 && now >= target.routeLightsRetryAt) {
    target.routeLightsRetryAt = 0
    const url = target.mapData.trafficLights
    if (url) {
      void loadTrafficLights(url).then((lights) => {
        target.routeLights = lights
        target.routeLightsKey = '\0'
        if (lights === null) target.routeLightsRetryAt = performance.now() + ROUTE_LIGHT_RETRY_MS
      })
    }
  }
  const drawn = target.drawnRoute
  const progress = target.routeProgress
  // 換路線／取消路線：清空穩定狀態，舊路線的燈不留到新路線；
  // 同一路線進度一幀為 null 只餵空結果，穩定器保留已顯示的燈，
  // 不再一幀清空來源（Yu 2026-12-25 實機忽有忽無）。
  const routeIdentity = drawn?.sourceRoute ?? null
  if (routeIdentity !== target.routeLightRoute) {
    target.routeLightRoute = routeIdentity
    resetRouteLightStability(target.routeLightStability)
    target.routeLightsKey = '\0'
  }
  const computed =
    target.routeLights && drawn?.sourceRoute && progress
      ? routeTrafficLights(target.routeLights, drawn.segments, progress, 3, 1500)
      : []
  const lights = routeIdentity
    ? stabilizeRouteLights(target.routeLightStability, computed, now, 3)
    : []
  const key = lights.map((light) => `${light.id}:${routeLightLabel(light.distance)}`).join('|')
  target.routeLightsAt = now
  if (key === target.routeLightsKey) return
  target.routeLightsKey = key
  const features: Record<string, unknown>[] = []
  for (const light of lights) {
    // 徽章在行車方向右側（英國靠左亦在路外側的右手邊引線，
    // 與高德一致放路線右方，不壓藍線）。
    const badge: Point = [
      light.at[0] - light.dir[1] * ROUTE_LIGHT_BADGE_OFFSET_M,
      light.at[1] + light.dir[0] * ROUTE_LIGHT_BADGE_OFFSET_M,
    ]
    const label = routeLightLabel(light.distance)
    // 徽章圖像先註冊再寫來源：靠 styleimagemissing 補註冊時首幀
    // 徽章空白，距離每變一格便閃一幀。
    const badgeId = `${ROUTE_LIGHT_BADGE_PREFIX}${label}`
    if (!target.glMap.hasImage(badgeId)) {
      const pixelRatio = window.devicePixelRatio || 1
      target.glMap.addImage(badgeId, drawRouteLightBadge(label, pixelRatio), { pixelRatio })
    }
    features.push(lineFeature([light.at, badge], { kind: 'leader' }))
    features.push({
      type: 'Feature',
      properties: { kind: 'light' },
      geometry: { type: 'Point', coordinates: toLngLat(...light.at) },
    })
    features.push({
      type: 'Feature',
      properties: { kind: 'badge', image: badgeId },
      geometry: { type: 'Point', coordinates: toLngLat(...badge) },
    })
  }
  source.setData({ type: 'FeatureCollection', features } as RouteSourceData)
}

/** 顯示預覽路線上的交通狀況（traffic.ts，TruckersMP）；傳空陣列清除。 */
export function showTraffic(stretches: readonly TrafficStretch[]) {
  const source = session?.glMap.getSource<GeoJSONSource>(TRAFFIC_SOURCE)
  if (!source) return
  source.setData({
    type: 'FeatureCollection',
    features: stretches.filter(({ line }) => line.length > 1).map(({ line, level }) => lineFeature(line, { level })),
  })
}

// ---------------------------------------------------------------------------
// 掛載：地圖在最新顯示它的畫面中，幀迴圈隨之啟停
// ---------------------------------------------------------------------------

/** 顯示地圖的畫面棧，最新在最後：地圖在最新者內，其關閉後回到前一個。 */
const hostStack: { element: HTMLElement; interactive: boolean }[] = []
let frameHandle: number | null = null

/** 在 host 顯示即時地圖並跟隨貨車（interactive 時玩家可移動），直至呼叫
 * 回傳的函數（地圖保持存活，供下一個畫面即時開啟）。 */
export function showLiveMap(
  host: HTMLElement,
  data: MapData,
  appearance: Appearance,
  interactive: boolean,
): () => void {
  startTruckTracking()
  if (session?.mapData !== data) {
    if (frameHandle !== null) cancelAnimationFrame(frameHandle)
    frameHandle = null
    session?.glMap.remove()
    session = buildSession(data, appearance)
    // 開發用：由瀏覽器主控台檢查地圖。
    if (import.meta.env.DEV)
      Object.assign(window, {
        yestplayMap: session.glMap,
        yestplayRaised: session.raisedRoadLayer,
        yestplayMeshes: session.buildingMeshLayer,
      })
  }
  session.wantedAppearance = appearance
  applyAppearance(session)
  const entry = { element: host, interactive }
  hostStack.push(entry)
  mountInLatestHost()
  return () => {
    hostStack.splice(hostStack.lastIndexOf(entry), 1)
    mountInLatestHost()
  }
}

/** 把地圖放進最新顯示它的畫面；有畫面顯示期間跟隨貨車。 */
function mountInLatestHost() {
  if (!session) return
  const current = session
  const host = hostStack.at(-1)
  if (!host) {
    current.containerEl.remove()
    if (frameHandle !== null) cancelAnimationFrame(frameHandle)
    frameHandle = null
    return
  }
  if (current.containerEl.parentElement !== host.element) {
    host.element.appendChild(current.containerEl)
    current.glMap.resize()
    // 直接貼上貨車，不由舊鏡頭位置緩入。
    current.dampedCamera = null
  }
  if (current.canInteract !== host.interactive) applyInteractivity(current, host.interactive)
  if (frameHandle === null) {
    let lastFrameAt = performance.now()
    const display = displayClock()
    frameHandle = requestAnimationFrame(function step(now) {
      frameHandle = requestAnimationFrame(step)
      // 每個顯示幀畫，或在高刷新螢幕上均勻隔幾幀畫（frameCap.ts）：此處每幀
      // 都重畫視野內全部立體建築（玩家日誌 2026-10-27：市鎮內駕駛室頁佔用
      // 達 4 倍），而 host 每秒 60 幀交給遊戲的畫面，須來得均勻且密於 60。
      const frameMs = display.tick(now)
      if (!mapFrameDue(now, lastFrameAt, frameMs)) return
      const dt = Math.min(now - lastFrameAt, 100)
      lastFrameAt = now
      applyAppearance(current)
      applyOwnedGarages(current)
      drawOtherPlayers(current, now)
      updateRouteTraffic(current, now)
      updateRouteDrawing(current, now)
      updateRouteTrafficLights(current, now)
      updateCanopyHiding(current, now)
      current.raisedRoadLayer?.update(now)
      current.buildingMeshLayer?.update(now)
      stepCamera(current, now, dt)
      placePlaceNames(current)
      maybeSaveView(current, now)
    })
  }
}

// ---------------------------------------------------------------------------
// 候選路線（出發前選擇）
// ---------------------------------------------------------------------------

/** 點按候選路線：挑 point 下方的那條；已選中者亦經此處（共用路段）時
 * 保持已選中。 */
function handleOfferedTap(target: MapSession, point: { x: number; y: number }, pick: (index: number) => void) {
  const { glMap } = target
  const layers = OFFERED_LAYER_IDS.filter((id) => glMap.getLayer(id))
  if (layers.length === 0) return
  const hits = glMap.queryRenderedFeatures(
    [
      [point.x - OFFERED_TAP_PX, point.y - OFFERED_TAP_PX],
      [point.x + OFFERED_TAP_PX, point.y + OFFERED_TAP_PX],
    ],
    { layers },
  )
  const indices = hits.map((hit) => hit.properties?.index).filter((index): index is number => typeof index === 'number')
  if (indices.length === 0 || hits.some((hit) => hit.properties?.picked === true)) return
  pick(indices[0])
}

/** 搜尋面板遮住地圖左緣多少像素（地圖自身單位）：候選路線在面板旁取景。 */
function searchPanelCoverPx(glMap: maplibregl.Map): number {
  const container = glMap.getContainer()
  const box = container.getBoundingClientRect()
  const panel = document.querySelector('.map-tile .map-search')?.getBoundingClientRect()
  if (!panel || box.width === 0) return 0
  // 畫面可能縮放：地圖 padding 用其自身像素。
  return Math.max(0, (panel.right - box.left) * (container.clientWidth / box.width))
}

/** 多條折線的座標範圍（逐點掃描：長路線點太多，不能展開入 Math.min）。 */
function linesBounds(lines: Point[][]): [number, number, number, number] {
  let [x0, x1, z0, z1] = [Infinity, -Infinity, Infinity, -Infinity]
  for (const [x, z] of lines.flat()) {
    ;[x0, x1, z0, z1] = [Math.min(x0, x), Math.max(x1, x), Math.min(z0, z), Math.max(z1, z)]
  }
  return [x0, x1, z0, z1]
}

/** 顯示出發前候選路線（lines 各為 [x, z] 米座標），picked 以路線藍色
 * 疊在其餘之上，點按其線時以索引呼叫 onPick；傳空陣列清除。 */
export function showOfferedRoutes(lines: Point[][], picked: number | null, onPick?: (index: number) => void) {
  const source = session?.glMap.getSource<GeoJSONSource>(OFFERED_SOURCE)
  if (!session || !source) return
  session.onOfferedPick = lines.length > 0 ? (onPick ?? null) : null
  // 有候選：地圖俯視顯示全部（仿 Apple Maps Directions），取景於搜尋面板
  // 留下的空間；候選消失：回到貨車。
  if (lines.length > 0 && !session.showingOffered) {
    enterBrowse(session)
    session.showingOffered = true
    const [x0, x1, z0, z1] = linesBounds(lines)
    if (x0 < x1 || z0 < z1) {
      const [lng0, lat0] = toLngLat(x0, z1)
      const [lng1, lat1] = toLngLat(x1, z0)
      session.glMap.fitBounds(
        [
          [lng0, lat0],
          [lng1, lat1],
        ],
        {
          padding: { top: 60, right: 60, bottom: 60, left: searchPanelCoverPx(session.glMap) + 40 },
          pitch: 0,
          bearing: 0,
          duration: 900,
        },
      )
    }
  } else if (lines.length === 0 && session.showingOffered) {
    session.showingOffered = false
    // 以候選顯示前的縮放回貨車：拉遠看全部是地圖所為，非玩家選擇
    // （owner 2026-10-21）。
    session.browseStartZoom = session.glMap.getZoom()
    recentreLiveMap()
  }
  // 已選中者最後畫：共用路段上疊在其餘之上。
  const drawOrder = lines
    .map((line, index) => ({ line, index, picked: index === picked }))
    .sort((a, b) => +a.picked - +b.picked)
  source.setData({
    type: 'FeatureCollection',
    features: drawOrder
      .filter(({ line }) => line.length > 1)
      .map(({ line, index, picked }) => lineFeature(line, { picked, index })),
  })
}

// ---------------------------------------------------------------------------
// 對外控制：進度查詢、外觀、回正、北向上、縮放
// ---------------------------------------------------------------------------

/** 地圖所畫路線與本幀貨車進度（null：無路線，或貨車尚未定位到路線上）。 */
export function liveRouteProgress(): { spans: Spans; progress: Progress } | null {
  const spans = session?.drawnRoute?.segments
  const progress = session?.routeProgress
  return spans && spans.length > 0 && progress ? { spans, progress } : null
}

export function setLiveMapAppearance(appearance: Appearance) {
  if (!session) return
  session.wantedAppearance = appearance
  applyAppearance(session)
}

/** 快速停靠預覽標記（null：無預覽中）；標記樣式在 quickStop.css。 */
let previewMarker: maplibregl.Marker | null = null

/** 預覽一個地點：平滑平移縮放到該處、北向上俯視、醒目針標記，
 * 進入瀏覽模式令回正箭頭出現（一鍵回跟隨）；關面板時由
 * endPlacePreview 自動回跟隨，不困住玩家。面板在右側，取景右留白
 * 令地點落在面板左邊可見區。 */
export function previewPlaceOnMap(at: [number, number]) {
  if (!session || !session.canInteract) return
  enterBrowse(session)
  session.northUpMode = false
  if (!previewMarker) {
    const element = document.createElement('div')
    element.className = 'yp-preview-pin'
    element.innerHTML =
      '<svg viewBox="0 0 48 48" aria-hidden="true"><path d="M24 4c-8 0-14 6-14 14 0 10 14 26 14 26s14-16 14-26c0-8-6-14-14-14Z" fill="currentColor"/><circle cx="24" cy="18" r="6" fill="#08222a"/></svg>'
    previewMarker = new maplibregl.Marker({ element, pitchAlignment: 'viewport', rotationAlignment: 'viewport' })
  }
  previewMarker.setLngLat(at).addTo(session.glMap)
  session.glMap.easeTo({
    center: at,
    zoom: Math.max(session.glMap.getZoom(), 15.5),
    bearing: 0,
    pitch: 0,
    padding: { top: 40, right: Math.min(600, session.glMap.getContainer().clientWidth * 0.45), bottom: 120, left: 40 },
    duration: 700,
  })
}

/** 結束地點預覽（關快速停靠面板時）：移除標記並滑翔回跟隨貨車。 */
export function endPlacePreview() {
  if (!previewMarker) return
  previewMarker.remove()
  previewMarker = null
  recentreLiveMap()
}

/** 滑翔回貨車身後（回正箭頭）：由瀏覽位置或北向上切回。 */
export function recentreLiveMap() {
  if (previewMarker) {
    previewMarker.remove()
    previewMarker = null
  }
  if (!session || (session.cameraMode !== 'browse' && !session.northUpMode)) return
  session.northUpMode = false
  startReturnGlide(session)
  useMapBrowsing.setState({ browsing: false })
}

/** 轉北向上俯視仍跟隨貨車（點羅盤，仿 CarPlay 地圖）；回正箭頭出現，
 * 按下切回追隨視角（owner 2026-10-21）。 */
export function northUpLiveMap() {
  if (!session || session.northUpMode) return
  session.northUpMode = true
  startReturnGlide(session)
  useMapBrowsing.setState({ browsing: true })
}

/** 由目前位置滑翔至跟隨鏡頭（stepCamera）：車後追隨或北向上。 */
function startReturnGlide(target: MapSession) {
  const { glMap } = target
  // 瀏覽期間玩家自選的縮放（滾輪／按鈕）保留：鏡頭以該縮放跟隨。
  if (target.cameraMode === 'browse' && Math.abs(glMap.getZoom() - target.browseStartZoom) > 0.01) {
    const speed = truckAt(truckTrack, performance.now() - FOLLOW_DELAY_MS)?.speed ?? 0
    target.followZoomOffset = zoomOffsetFor(glMap.getZoom(), speed)
  }
  target.returnGlide = {
    startPose: currentPose(glMap),
    startTopPadding: glMap.getPadding().top ?? 0,
    startedAt: performance.now(),
  }
  target.cameraMode = 'return'
  glMap.scrollZoom.disable()
}

/** 縮放一級（1 放大／-1 縮小）：跟隨鏡頭拉近推遠，或瀏覽中的地圖。 */
export function zoomLiveMap(direction: 1 | -1) {
  if (!session) return
  session.lastTouchedAt = performance.now()
  // 瀏覽中，或無貨車可跟隨（尚未有貨車：鏡頭只跟隨貨車），縮放地圖本身。
  const following = truckAt(truckTrack, performance.now() - FOLLOW_DELAY_MS) !== null
  if (session.cameraMode === 'browse' || !following) {
    session.glMap.easeTo({ zoom: session.glMap.getZoom() + direction, duration: 300 })
  } else {
    session.followZoomOffset = clampZoomOffset(session.followZoomOffset + direction)
  }
}

// ---------------------------------------------------------------------------
// 地名排版
// ---------------------------------------------------------------------------

/** 顯示放得下的地名：只考慮此縮放下夠近的地點（傾斜視角望到地平線，
 * 遠處全擠在一起，且遊戲內城市間距短），其中不與更重要地名重疊者。 */
function placePlaceNames(target: MapSession) {
  const { glMap, placeNames } = target
  const centre = glMap.getCenter().toArray() as [number, number]
  const { clientWidth: width, clientHeight: height } = glMap.getContainer()
  // 視角有變才重排：排版要投影每個地名。
  const viewKey = `${centre} ${glMap.getZoom()} ${glMap.getBearing()} ${glMap.getPitch()} ${width}x${height}`
  if (viewKey === target.labelsPlacedKey) return
  target.labelsPlacedKey = viewKey
  const range = labelRange(glMap.getZoom(), width)
  const boxes = placeNames.map((entry) => {
    if (metresBetween(centre, entry.at) > range) return null
    const { x, y } = glMap.project(entry.at)
    if (x < -entry.width || x > width + entry.width || y < -entry.height || y > height + entry.height) return null
    return { x, y, width: entry.width, height: entry.height }
  })
  const shown = placeLabels(boxes, PLACE_NAME_GAP_PX)
  placeNames.forEach(({ marker }, index) => {
    const visible = marker.getElement().isConnected
    if (shown.has(index) && !visible) marker.addTo(glMap)
    else if (!shown.has(index) && visible) marker.remove()
  })
}

// ---------------------------------------------------------------------------
// 屋簷遮擋：貨車正下方的屋頂不畫
// ---------------------------------------------------------------------------

/** 由查詢到的建築 feature 抽出屋簷形狀（Polygon／MultiPolygon）。 */
function canopyShapesOf(features: ReturnType<maplibregl.Map['querySourceFeatures']>): Canopy[] {
  return features.flatMap((feature) => {
    const id = feature.properties?.id
    const geometry = feature.geometry
    if (typeof id !== 'number') return []
    if (geometry.type === 'Polygon') return [{ id, rings: geometry.coordinates as [number, number][][] }]
    if (geometry.type === 'MultiPolygon') {
      return geometry.coordinates.map((rings: number[][][]) => ({ id, rings: rings as [number, number][][] }))
    }
    return []
  })
}

/** 貨車正下方的屋簷（加油站／邊境檢查站屋頂）不入立體建築，其餘照畫
 * （owner 2026-10-22：屋頂會遮住貨車）。資料來自已載入磚塊；圖層 filter
 * 只在集合變化時改。 */
function updateCanopyHiding(target: MapSession, now: number) {
  const { canopyState, glMap } = target
  if (now - canopyState.checkedAt < CANOPY_CHECK_MS || !glMap.getLayer(BUILDING_LAYER)) return
  canopyState.checkedAt = now
  const truck = truckTrack.at(-1)
  if (!truck) return
  const found = glMap.querySourceFeatures(MAP_SOURCE, {
    sourceLayer: 'building',
    filter: ['==', ['get', 'kind'], 'canopy'],
  })
  const hidden = canopiesOver(canopyShapesOf(found), toLngLat(truck.x, truck.z))
  const key = hidden.join(',')
  if (key === canopyState.hiddenKey) return
  canopyState.hiddenKey = key
  glMap.setFilter(BUILDING_LAYER, buildingFilter(hidden))
}

// ---------------------------------------------------------------------------
// 白色轉彎箭頭（貼合地形，Yu 2026-12-21 定案款式，幾何與樣式不動）
// ---------------------------------------------------------------------------

/** 貼合地形箭頭的圖層／來源 id（自家命名，樣式重載後由 updateTurnArrow 重建）。 */
const ARROW_SOURCE_ID = 'yp-turn-arrow'
const ARROW_SHAFT_ID = 'yp-turn-arrow-shaft'
const ARROW_HEAD_ID = 'yp-turn-arrow-head'
/** 舊版深色描邊（casing）圖層 id：Yu 2026-12-21 要求箭頭裏面不要任何線條，
 * 純實心白箭頭，殘留圖層（開發熱更新）一律移除（見 ensureArrowLayers）。 */
const ARROW_LEGACY_CASING_IDS = ['yp-turn-arrow-casing', 'yp-turn-arrow-head-casing']

/** 確保箭頭來源與圖層存在（換外觀重載樣式後會消失，逐幀檢查、缺了重建）。 */
function ensureArrowLayers(glMap: maplibregl.Map) {
  if (!glMap.getSource(ARROW_SOURCE_ID)) {
    glMap.addSource(ARROW_SOURCE_ID, { type: 'geojson', data: EMPTY_LINE_DATA })
  }
  // 純實心白箭頭（Yu 2026-12-21）：不要任何描邊線條，舊版 casing 圖層殘留先移除。
  for (const legacyId of ARROW_LEGACY_CASING_IDS) {
    if (glMap.getLayer(legacyId)) glMap.removeLayer(legacyId)
  }
  if (!glMap.getLayer(ARROW_SHAFT_ID)) {
    glMap.addLayer({
      id: ARROW_SHAFT_ID,
      type: 'line',
      source: ARROW_SOURCE_ID,
      filter: ['==', ['get', 'part'], 'shaft'],
      layout: { 'line-cap': 'round', 'line-join': 'round' },
      paint: { 'line-color': '#ffffff', 'line-width': ['*', ['get', 'w'], 21] },
    })
  }
  // 箭頭是實心三角（Yu 款式）：只有白色填色，無描邊。舊版 V 形筆畫同 id 殘留
  // （開發熱更新）類型不同，先移除再以填色重建。
  const oldHead = glMap.getLayer(ARROW_HEAD_ID)
  if (oldHead && oldHead.type !== 'fill') glMap.removeLayer(ARROW_HEAD_ID)
  if (!glMap.getLayer(ARROW_HEAD_ID)) {
    glMap.addLayer({
      id: ARROW_HEAD_ID,
      type: 'fill',
      source: ARROW_SOURCE_ID,
      filter: ['==', ['get', 'part'], 'head'],
      paint: { 'fill-color': '#ffffff' },
    })
  }
}

/**
 * 白色轉彎箭頭（貼合地形版）：箭身是路線折線本身的一段（route.ts turnArrowPath
 * 逐點取樣），以 GeoJSON 線圖層平貼路面繪製——路怎樣彎箭怎樣彎，隨地圖傾斜、
 * 旋轉、縮放，不再是浮在地圖上的固定圖標。樣式是 Yu 2026-12-21 選定的
 * 款式（他給的參考圖），與轉向卡 ManeuverGlyph 統一：實心粗箭身均勻
 * 不漸細、圓頭圓角，箭頭是實心大三角、圓角。純實心白箭頭，裏面不要任何
 * 線條（Yu 2026-12-21）：無描邊、無 casing，只有白色箭身加白色三角。
 * 無路線／即將到達不顯示。
 */
function updateTurnArrow(
  target: MapSession,
  route: LiveState['route'],
  routeNext: number,
  distanceLeft: number,
  laneVisible: boolean,
) {
  const drawn = target.drawnRoute
  const guidance = route ? guidanceOf(route.distances, route.maneuvers, routeNext, distanceLeft) : null
  // 縮放越遠箭頭地理尺寸越大（0.25 級量化，避免逐幀重畫），螢幕上保持明顯。
  const arrowScale = Math.round(Math.min(4, Math.max(1, 2 ** (16.2 - target.glMap.getZoom()))) * 4) / 4
  // 箭頭退場看綠帶實際可見：接近段已配對、綠帶 features 真非空、
  // 縮放夠近（14 遲滯，樣式 minzoom 14 以下綠帶不畫、箭頭必須
  // 在場）、未越過 maneuver、非圓環／掉頭。任一不成立箭頭照舊，
  // 不出現綠帶與箭頭同時缺席的空窗。轉彎距離卡不受影響。
  const zoomNow = target.glMap.getZoom()
  if (zoomNow >= 14.4) target.laneArrowStandDown = true
  else if (zoomNow < 14.15) target.laneArrowStandDown = false
  const guided =
    guidance?.step.kind === 'turn' &&
    route &&
    laneVisible &&
    target.laneArrowStandDown &&
    routeNext <= guidance.step.maneuver.node + 1 &&
    guidance.step.maneuver.turn !== 'roundabout' &&
    guidance.step.maneuver.turn !== 'u-turn'
      ? laneGuideCoversApproach(route.laneGuides, guidance.step.maneuver.node)
      : false
  const path =
    guidance?.step.kind === 'turn' && drawn && !guided
      ? turnArrowPath(drawn.segments, guidance.step.maneuver.node, arrowScale)
      : null
  ensureArrowLayers(target.glMap)
  const source = target.glMap.getSource<GeoJSONSource>(ARROW_SOURCE_ID)
  if (!source) return
  const key = path
    ? `${path.line[0][0].toFixed(1)},${path.line[0][1].toFixed(1)},${path.line[path.line.length - 1][0].toFixed(1)},${path.line[path.line.length - 1][1].toFixed(1)},${path.line.length}`
    : ''
  if (key !== target.arrowKeyShown) {
    target.arrowKeyShown = key
    if (!path) {
      source.setData(EMPTY_LINE_DATA)
    } else {
      // 純實心白箭頭：只有白色箭身加白色實心三角，無任何描邊線條。
      const shaft = path.line.map(([x, z]) => toLngLat(x, z))
      const ring = path.head.map(([x, z]) => toLngLat(x, z))
      const closed = [...ring, ring[0]]
      const features: object[] = [
        { type: 'Feature', properties: { part: 'shaft', w: 1 }, geometry: { type: 'LineString', coordinates: shaft } },
        { type: 'Feature', properties: { part: 'head', w: 1 }, geometry: { type: 'Polygon', coordinates: [closed] } },
      ]
      source.setData({ type: 'FeatureCollection', features } as RouteSourceData)
    }
  }
  // 線寬跟路線寬度走（縮放變化 0.25 級才更新，避免逐幀改 paint）。
  const zoom = Math.round(target.glMap.getZoom() * 4) / 4
  if (path && zoom !== target.arrowZoomShown) {
    target.arrowZoomShown = zoom
    const width = Math.min(44, Math.max(20, routeWidth(zoom) * 1.6))
    target.glMap.setPaintProperty(ARROW_SHAFT_ID, 'line-width', ['*', ['get', 'w'], width])
  }
}

/**
 * 行車線高亮（laneGuide.ts）：只畫 guidance 下一個 maneuver 之前
 * 最早一組的可用車道帶，綠色光暈在藍線之下（style.ts 圖層）。
 * 無路線／已駛過／已到達即清空，不殘留上一條路線的帶。綠帶
 * 身後裁剪至貨車位置、首段裁至轉向前 LANE_GUIDE_AHEAD_M，
 * 不整段亮在身後或千米外。高架 span 的帶按路線同一高度邏輯
 * 切走平面部分，不平貼地面透出橋下。回傳綠帶 features 是否
 * 真非空，供箭頭退場判定（共用同一可見旗標）。
 */
function updateLaneGuide(
  target: MapSession,
  route: LiveState['route'],
  routeNext: number,
  capSpan: number | null,
  arrived: boolean,
): boolean {
  const source = target.glMap.getSource<GeoJSONSource>(LANE_GUIDE_SOURCE)
  if (!source) {
    target.laneGuideVisible = false
    return false
  }
  const drawn = target.drawnRoute
  const progress = target.routeProgress
  const guides =
    route && drawn && !arrived ? activeLaneGuides(route.laneGuides, Math.max(routeNext - 1, 0), capSpan) : []
  // 裁剪隨貨車移動：位置每 25 米一格入鍵，停車不重畫、行駛定期重裁。
  const bucket = progress ? `${Math.floor(progress.at[0] / 25)},${Math.floor(progress.at[1] / 25)}` : ''
  const key =
    guides.length === 0
      ? ''
      : `${route?.id}:${guides[0].maneuverSpan}:${guides.map((g) => g.span).join(',')}:${drawn?.heightsTileStamp ?? ''}:${bucket}`
  if (key === target.laneGuideKeyShown) return target.laneGuideVisible
  target.laneGuideKeyShown = key
  if (!route || !drawn || guides.length === 0) {
    source.setData(EMPTY_LINE_DATA)
    target.laneGuideVisible = false
    return false
  }
  const maneuverSpan = guides[0].maneuverSpan
  // 各 span 起點離轉向 span 起點的沿線距離（米），供 1200 上限裁剪。
  const spanLength = (span: number) => polylineLength(drawn.segments[span] ?? [])
  const toManeuver = (span: number) => {
    let total = 0
    for (let at = span; at < maneuverSpan; at++) total += spanLength(at)
    return total
  }
  const features: object[] = []
  for (const guide of guides) {
    const spanPoints = drawn.segments[guide.span] ?? []
    for (const band of guide.bands) {
      const raw = laneBandLine(drawn.segments, guide, band)
      if (!raw) continue
      const total = polylineLength(raw)
      // 首段上限：帶起點離轉向超過上限時，只留最後一段。
      let fromM = Math.max(0, toManeuver(guide.span) - LANE_GUIDE_AHEAD_M)
      // 身後裁剪：貨車所在 span 的帶只留貨車前方；已駛過的 span 不畫。
      if (progress && guide.span < progress.span) continue
      if (progress && guide.span === progress.span) {
        const behind = alongPolyline(raw, progress.at)
        if (behind !== null) fromM = Math.max(fromM, behind)
      }
      const line = cropPolyline(raw, fromM, total)
      if (line.length < 2) continue
      const heights = raw.map((_, index) => drawn.pointHeights.get(spanPoints[index]) ?? 0)
      const heightNear = (point: Point) => {
        let best = 0
        let bestOff = Infinity
        raw.forEach((at, index) => {
          const off = Math.hypot(at[0] - point[0], at[1] - point[1])
          if (off < bestOff) {
            bestOff = off
            best = heights[index] ?? 0
          }
        })
        return best
      }
      const { flat } = cutRaised(line, heightNear)
      for (const part of flat) {
        if (part.length < 2) continue
        features.push({
          type: 'Feature',
          properties: { preferred: band.preferred, dedicated: band.dedicated },
          geometry: { type: 'LineString', coordinates: part.map(([x, z]) => toLngLat(x, z)) },
        })
      }
    }
  }
  source.setData({ type: 'FeatureCollection', features } as RouteSourceData)
  target.laneGuideVisible = features.length > 0
  return target.laneGuideVisible
}

// ---------------------------------------------------------------------------
// 路線繪製
// ---------------------------------------------------------------------------

/** 畫遊戲 GPS 路線（route.ts）：路線變化時重建分段；貨車前方部分隨移動
 * 更新——餘段只在貨車進入下一段時重畫，頭段（至貨車所在段末）每半米
 * 重畫，停車時地圖閒置。樣式未載入完來源不存在，下幀再試。 */
function updateRouteDrawing(target: MapSession, now: number) {
  const { glMap, finishMarker } = target
  const restSource = glMap.getSource<GeoJSONSource>(ROUTE_SOURCE)
  const headSource = glMap.getSource<GeoJSONSource>(ROUTE_HEAD_SOURCE)
  target.routeProgress = null
  if (!restSource || !headSource) return
  const { route, routeNext, telemetry } = useLive.getState()
  if (target.drawnRoute?.sourceRoute !== route) {
    target.drawnRoute = {
      sourceRoute: route,
      segments: route ? routeSpans(route.nodes, route.paths, route.shifts) : [],
      restDrawnAfter: null,
      headDrawnFrom: null,
      pointHeights: new Map(),
      heightsTileStamp: null,
      restRaisedLines: [],
      headRaisedLines: [],
    }
    const end = route?.nodes.at(-1)
    if (end) {
      finishMarker.setLngLat(toLngLat(...end.position))
      if (!finishMarker.getElement().isConnected) finishMarker.addTo(glMap)
    } else {
      restSource.setData(EMPTY_LINE_DATA)
      headSource.setData(EMPTY_LINE_DATA)
      target.raisedRoadLayer?.showRoute([])
      finishMarker.remove()
    }
  }
  const drawn = target.drawnRoute
  // 高度重算前移：箭頭與綠帶的高度切分要用本幀高度，不用上一幀。
  if (route && target.raisedRoadLayer && drawn.heightsTileStamp !== target.raisedRoadLayer.tilesChanged()) {
    drawn.heightsTileStamp = target.raisedRoadLayer.tilesChanged()
    drawn.pointHeights = routeHeights(drawn.segments, route.heights, target.raisedRoadLayer.surfaceAt)
    drawn.restDrawnAfter = null
    drawn.headDrawnFrom = null
    target.laneGuideKeyShown = 'heights-changed'
  }
  const truck = truckAt(truckTrack, now - FOLLOW_DELAY_MS)
  // 貨車朝向的地面向量（x 東、z 南），由羅盤方位換算。
  const facing = truck && headingVector(bearingOf(truck.heading))
  const found = route && truck ? progressOf(drawn.segments, routeNext, [truck.x, truck.z], facing ?? undefined) : null
  // 未到路線起點：線由貨車連至起點，貨車按實際位置顯示。
  const approach = found && truck && facing ? approachLine(drawn.segments, found, [truck.x, truck.z], facing) : null
  target.routeProgress = found && truck && approach ? { ...found, at: [truck.x, truck.z], distance: 0 } : found
  const progress = target.routeProgress
  // guidance 下一個 maneuver 為綠帶上限；已到達（距離近零或
  // guidance 報到達）清除綠帶，不殘留終點前一組。
  const distanceLeft = telemetry?.navigationDistance ?? 0
  const guidance = route ? guidanceOf(route.distances, route.maneuvers, routeNext, distanceLeft) : null
  const capSpan =
    (guidance?.step as { maneuver?: { node: number } } | undefined)?.maneuver?.node ?? null
  const arrived = Boolean(route) && ((guidance?.step.kind as string | undefined) === 'arrive' || (distanceLeft > 0 && distanceLeft < 25))
  const laneVisible = updateLaneGuide(target, route, routeNext, capSpan, arrived)
  updateTurnArrow(target, route, routeNext, distanceLeft, laneVisible)
  if (!progress) return
  const { pointHeights } = drawn
  if (progress.span !== drawn.restDrawnAfter) {
    const { flat, raised } = cutRaised(restLine(drawn.segments, progress.span), (point) => pointHeights.get(point) ?? 0)
    restSource.setData(multiLineData(flat))
    drawn.restRaisedLines = raised
    drawn.restDrawnAfter = progress.span
    drawn.headDrawnFrom = null
  }
  const movedM = drawn.headDrawnFrom
    ? Math.hypot(progress.at[0] - drawn.headDrawnFrom[0], progress.at[1] - drawn.headDrawnFrom[1])
    : Infinity
  if (movedM >= ROUTE_HEAD_REDRAW_M) {
    const line = approach ? [...approach, ...drawn.segments[0].slice(1)] : headLine(drawn.segments, progress)
    const atHeight = heightOnSpan(drawn.segments[progress.span], progress, pointHeights)
    const { flat, raised } = cutRaised(line, (point) =>
      point === progress.at ? atHeight : (pointHeights.get(point) ?? 0),
    )
    headSource.setData(multiLineData(flat))
    drawn.headRaisedLines = raised
    drawn.headDrawnFrom = progress.at
    target.raisedRoadLayer?.showRoute([...drawn.headRaisedLines, ...drawn.restRaisedLines])
  }
}

// ---------------------------------------------------------------------------
// 鏡頭跟隨與滑翔
// ---------------------------------------------------------------------------

function stepCamera(target: MapSession, now: number, dt: number) {
  const truck = truckAt(truckTrack, now - FOLLOW_DELAY_MS)
  const { glMap, truckMarker } = target
  if (!truck) return

  // 貨車標記無論鏡頭如何都跟貨車：在路線上時貼在路中心。
  const shownAt: Point = target.routeProgress
    ? snapToRoute(target.routeProgress, [truck.x, truck.z])
    : [truck.x, truck.z]
  const position = toLngLat(...shownAt)
  const bearing = bearingOf(truck.heading)
  truckMarker.setLngLat(position).setRotation(bearing)
  if (target.raisedRoadLayer) {
    // 在立體道路上就升上去，平滑過渡：偏出路邊一點不是墜落。
    const surface = target.raisedRoadLayer.surfaceAt(shownAt[0], shownAt[1], truck.y, SURFACE_TOLERANCE_M)
    target.truckLiftM += ((surface?.drawn ?? 0) - target.truckLiftM) * Math.min(dt / TRUCK_LIFT_MS, 1)
    truckMarker.setOffset(target.raisedRoadLayer.screenLift(shownAt[0], shownAt[1], target.truckLiftM))
    // 路線終點旗同樣貼在終點路面高度。
    const end = target.drawnRoute?.segments.at(-1)?.at(-1)
    if (end)
      target.finishMarker.setOffset(
        target.raisedRoadLayer.screenLift(end[0], end[1], target.drawnRoute?.pointHeights.get(end) ?? 0),
      )
  }
  if (!truckMarker.getElement().isConnected) truckMarker.addTo(glMap)

  if (target.cameraMode === 'browse') {
    if (!target.pointerDown && !target.showingOffered && now - target.lastTouchedAt > AUTO_RECENTRE_MS)
      recentreLiveMap()
    return
  }

  const zoom = Math.min(ZOOM_CEILING, Math.max(ZOOM_FLOOR, zoomForSpeed(truck.speed) + target.followZoomOffset))
  const height = glMap.getContainer().clientHeight
  // 車後追隨：朝貨車方向、傾斜、貨車偏下；北向上：俯視、貨車居中。
  const wanted = target.northUpMode
    ? { bearing: 0, pitch: 0, top: 0 }
    : { bearing, pitch: CHASE_TILT_DEG, top: height * (TRUCK_SCREEN_SHARE - 0.5) * 2 }
  const padding = { top: wanted.top, bottom: 0, left: 0, right: 0 }

  if (target.cameraMode === 'return' && target.returnGlide) {
    // 朝跟隨鏡頭的當前位置滑翔（滑翔期間貨車繼續行駛）。
    const t = (now - target.returnGlide.startedAt) / GLIDE_MS
    const eased = easeInOut(t)
    const towards = { center: position, zoom, bearing: wanted.bearing, pitch: wanted.pitch }
    const top = target.returnGlide.startTopPadding + (wanted.top - target.returnGlide.startTopPadding) * eased
    jumpCameraIfMoved(glMap, blendPose(target.returnGlide.startPose, towards, eased), { ...padding, top })
    if (t >= 1) {
      enterFollow(target)
      target.dampedCamera = { bearing: wanted.bearing, zoom }
    }
    return
  }

  target.dampedCamera = target.dampedCamera
    ? {
        bearing: dampBearing(target.dampedCamera.bearing, wanted.bearing, dt, HEADING_DAMP_MS),
        zoom: damp(target.dampedCamera.zoom, zoom, dt, ZOOM_DAMP_MS),
      }
    : { bearing: wanted.bearing, zoom }
  // 按鍵按住時鏡頭不動，讓拖動可以開始（移動鏡頭會取消拖動）。
  if (target.pointerDown) return
  const pose = {
    center: position,
    bearing: target.dampedCamera.bearing,
    zoom: target.dampedCamera.zoom,
    pitch: wanted.pitch,
  }
  jumpCameraIfMoved(glMap, pose, padding)
}

/** 移鏡頭至 pose，已在該處則不動：每次移動都重畫全圖，停車且鏡頭安定時
 * 地圖（及與遊戲共用的 GPU）保持閒置。 */
function jumpCameraIfMoved(
  glMap: maplibregl.Map,
  pose: CameraPose,
  padding: { top: number; bottom: number; left: number; right: number },
) {
  if (samePose(currentPose(glMap), pose) && Math.abs((glMap.getPadding().top ?? 0) - padding.top) < 0.01) return
  glMap.jumpTo({ ...pose, padding })
}

// 開發熱更新：本模組被替換時舊地圖一併移除，新圖不疊在舊圖上。
import.meta.hot?.dispose(() => {
  if (frameHandle !== null) cancelAnimationFrame(frameHandle)
  unsubscribeCabin?.()
  session?.containerEl.remove()
  session?.glMap.remove()
})

/**
 * 紅綠燈顯示鏈在地圖側的狀態（自檢用）：GeoJSON 來源是否存在且
 * 真載入完成（isSourceLoaded）、有否來源錯誤事件、圖層存在且
 * 可見、圖標素材有真像素（已註冊者查 getImage 像素，未註冊者
 * 試畫一次驗像素，不只看尺寸）。地圖尚未建立時各項為 null
 * （尚未知道，不當異常）；查詢持續拋錯由自檢計時升級為故障。
 */
let trafficLightImageDrawable: boolean | null = null
let trafficLightSourceError = false

/** 影像是否有真像素：非全透明像素夠多才算畫得出（空白圖不算通）。 */
function hasRealPixels(image: { width: number; height: number; data: ArrayLike<number> } | undefined): boolean {
  if (!image || image.width < 72 || image.height < 34 || image.data.length < image.width * image.height * 4) {
    return false
  }
  let opaque = 0
  for (let at = 3; at < image.data.length; at += 4) {
    if (image.data[at] > 0 && ++opaque > 200) return true
  }
  return false
}

export function trafficLightMapState(): {
  source: boolean | null
  layer: boolean | null
  image: boolean | null
  sourceLoaded: boolean | null
  sourceError: boolean
  laneSource: boolean | null
  laneLayer: boolean | null
} {
  const glMap = session?.glMap
  if (!glMap) return { source: null, layer: null, image: null, sourceLoaded: null, sourceError: false, laneSource: null, laneLayer: null }
  const imageId = `${PLACE_ICON_PREFIX}traffic-light`
  try {
    // 供行車線疊包次序檢查（store.ts）：地圖已建立並被自檢查過。
    ;(window as unknown as Record<string, unknown>).__yuhelmTrafficMapSeen = true
    ;(window as unknown as Record<string, unknown>).__yuhelmLaneMapSeen =
      Boolean(glMap.getSource(LANE_GUIDE_SOURCE)) && Boolean(glMap.getLayer('lane-guide'))
    let image: boolean
    if (glMap.hasImage(imageId)) {
      // 已註冊不代表畫得出：查註冊影像的真像素，空白圖當異常。
      const registered = glMap.getImage(imageId) as unknown as
        | { data?: { width: number; height: number; data: ArrayLike<number> } }
        | undefined
      image = hasRealPixels(registered?.data)
    } else {
      // 未註冊不代表壞：首次需要時才經 styleimagemissing 繪製。
      // 真正試畫一次驗像素（結果快取，自檢每秒重查不重畫）。
      if (trafficLightImageDrawable === null) {
        const drawn = drawPlaceIcon(
          'traffic-light',
          null,
          session?.paintedAppearance ?? 'light',
          1,
          getComputedStyle(document.body).fontFamily,
        )
        trafficLightImageDrawable = hasRealPixels(drawn)
      }
      image = trafficLightImageDrawable && parsePlaceIcon(imageId) !== null
    }
    const source = Boolean(glMap.getSource(TRAFFIC_LIGHT_SOURCE))
    return {
      source,
      layer:
        Boolean(glMap.getLayer('traffic-lights')) &&
        glMap.getLayoutProperty('traffic-lights', 'visibility') !== 'none',
      image,
      sourceLoaded: source ? glMap.isSourceLoaded(TRAFFIC_LIGHT_SOURCE) : false,
      sourceError: trafficLightSourceError,
      laneSource: Boolean(glMap.getSource(LANE_GUIDE_SOURCE)),
      laneLayer: Boolean(glMap.getLayer('lane-guide')),
    }
  } catch {
    // 樣式尚未載入完時查詢會拋錯：先當尚未知道；持續拋錯由
    // 自檢計時升級為故障，不永久隱形。
    return { source: null, layer: null, image: null, sourceLoaded: null, sourceError: trafficLightSourceError, laneSource: null, laneLayer: null }
  }
}
