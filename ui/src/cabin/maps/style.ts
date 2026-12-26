import type {
  DataDrivenPropertyValueSpecification,
  ExpressionSpecification,
  GeoJSONSourceSpecification,
  LayerSpecification,
  LightSpecification,
  StyleSpecification,
} from 'maplibre-gl'
import type { Appearance } from '../state/appearance'
import type { MapData } from './mapData'
import { NO_ENTRY_ICON, PLACE_ICON_PREFIX, PLACE_ICON_SIZE, SHADOW_ROOM } from './placeIcons'
import { pixelsPerMetre } from './projection'

/**
 * 地圖樣式總覽
 *
 * 本檔負責把瓦片資料翻成 MapLibre 樣式：地面與水體打底，遊戲劃定的區域色塊覆上，
 * 道路按等級與高架層次逐層疊起，最後才放路線、交通、其他玩家、路牌與地點圖示。
 * 配色走安靜克制的路線：街道以白色為主、快速道路用較重的灰，綠色只出現在遊戲
 * 本身標示為綠地之處；黃色刻意不用，以免與玩家已探索道路的慣例混淆。藍色保留
 * 給導航路線與玩家位置，讓駕駛時一眼分清。
 *
 * 瓦片圖層約定：海面鋪滿整個範圍、陸地覆於其上、水體按遊戲繪製、區域多邊形帶
 * 顏色索引與是否高架的標記、道路線條帶等級與實際寬度。地名標籤不在此繪製，
 * 由頁面以自家字體另行處理。
 */

// ---------------------------------------------------------------------------
// 來源識別與縮放門檻
// ---------------------------------------------------------------------------

/** 主地圖瓦片來源。 */
export const MAP_SOURCE = 'yestplay-map'
/** 沿途紅綠燈來源（高德式，Yu 2026-12-24 拍板）：只畫導航路線前方
 * 最近幾顆，liveMap 逐幀把投影到路線上標記＋引線＋距離徽章寫入此
 * 動態 GeoJSON 來源；全圖膠囊已取消，無路線時來源為空、不顯示。 */
export const TRAFFIC_LIGHT_SOURCE = 'yestplay-traffic-lights'
/** 沿途測速來源（builder 67）：liveMap 寫入投影標記＋引線＋徽章。 */
export const SPEED_CAMERA_SOURCE = 'yestplay-speed-cameras'
/** 道路表面瓦片來源：近距離時以道路真實形狀取代線條。 */
export const SURFACE_SOURCE = 'yestplay-surface'

/** 表面瓦片本身具備的縮放範圍；再拉近只作過度放大顯示。 */
const SURFACE_TILE_MIN_ZOOM = 13
const SURFACE_TILE_MAX_ZOOM = 15
/** 道路表面接手線條的縮放點；更遠時按等級繪製的線條較易閱讀。 */
const SURFACE_TAKEOVER_ZOOM = SURFACE_TILE_MAX_ZOOM
/** 線條在表面之上淡出的縮放跨度。 */
const LINE_FADE_SPAN = 0.5
/** 平面建築輪廓開始出現的縮放點，以及其淡入跨度。 */
const FLAT_BUILDING_ZOOM = 17.75
const FLAT_BUILDING_FADE = 0.3

/** 立體建築圖層識別。 */
export const BUILDING_LAYER = 'building'
/** 關閉立體建築時，貼地建築的平面輪廓圖層識別。 */
export const BUILDING_FLAT_LAYER = 'building-flat'

/**
 * 立體建築的光照強度。預設強度會令牆面接近黑色；調低後牆面只比屋頂深幾階，
 * 與平面建築的色階接近，駕駛室螢幕上較自然。
 */
export const BUILDING_LIGHT_STRENGTH = 0.15
/** 光源位置：距離、方位角與極角，單位為度。 */
export const BUILDING_LIGHT_SPHERE: [number, number, number] = [1.15, 210, 30]
const BUILDING_LIGHTING: LightSpecification = {
  anchor: 'viewport',
  color: '#ffffff',
  intensity: BUILDING_LIGHT_STRENGTH,
  position: BUILDING_LIGHT_SPHERE,
}
/** 建築開始升起的縮放點，再拉近一級後完全顯現。 */
const BUILDING_RISE_START = 15
export const BUILDING_RISE_ZOOMS = [BUILDING_RISE_START, BUILDING_RISE_START + 1] as const

/** 匯出範圍以外海面的來源，由頁面自行繪製，不需瓦片。 */
const OUTSIDE_SEA_SOURCE = 'yestplay-beyond'
/** 遊戲世界全景圖的來源：其海面覆於地面之上、瓦片之下。 */
const WORLD_PICTURE_SOURCE = 'yestplay-world'
/** 範圍外海面向外延伸的度數，足以蓋過最遠縮放下可見的區域。 */
const OUTSIDE_SEA_REACH = 20

/**
 * 範圍外海面的幾何：一個外框大矩形，中央挖出地圖範圍（或世界全景圖範圍，
 * 因全景圖自帶海面）的洞。外框與瓦片自身的海面略為重疊，接縫不會露白；
 * 洞內尚未載入之處顯示為地面色而非海色，避免把未載入的陸地誤認成海。
 */
function outsideSeaFrame([west, south, east, north]: [
  number,
  number,
  number,
  number,
]): GeoJSONSourceSpecification['data'] {
  const outerWest = west - OUTSIDE_SEA_REACH
  const outerSouth = south - OUTSIDE_SEA_REACH
  const outerEast = east + OUTSIDE_SEA_REACH
  const outerNorth = north + OUTSIDE_SEA_REACH
  return {
    type: 'Feature',
    properties: {},
    geometry: {
      type: 'Polygon',
      // 外環逆時針、內環（洞）順時針，依 GeoJSON 慣例。
      coordinates: [
        [
          [outerWest, outerSouth],
          [outerEast, outerSouth],
          [outerEast, outerNorth],
          [outerWest, outerNorth],
          [outerWest, outerSouth],
        ],
        [
          [west, south],
          [west, north],
          [east, north],
          [east, south],
          [west, south],
        ],
      ],
    },
  }
}

// ---------------------------------------------------------------------------
// 主題配色
// ---------------------------------------------------------------------------

/** 道路等級，由安靜到重要排列；較後者繪於較上層。 */
export const ROAD_CLASSES = ['rail', 'minor', 'local', 'trunk', 'motorway'] as const
export type RoadClass = (typeof ROAD_CLASSES)[number]

/** 一組深色或淺色主題的全部顏色。 */
interface ThemeColors {
  /** 陸地底色。 */
  landBase: string
  /** 海、湖、河等水體顏色。 */
  waterTone: string
  /** 遊戲區域顏色，依其索引排列。 */
  areaTones: [string, string, string, string]
  /** 服務區地面色，令地點在駕駛縮放下仍能與陸地分辨。 */
  serviceGround: string
  /**
   * 立體建築的底色。刻意壓得比平面建築深一點，經光照後屋頂亮度才與
   * 平面建築相若，不會在切換立體顯示時跳色。
   */
  buildingTone: string
  /** 近距離道路的填充與邊框色，按等級分。 */
  roadTones: Record<RoadClass, { fill: string; casing: string }>
  /**
   * 遠距離道路顏色（如與近距離不同）：深色主題下遠處是淺色線條、近處是
   * 深色帶狀，兩者在指定縮放區間內漸變銜接。
   */
  roadTonesFar?: Record<RoadClass, { fill: string; casing: string }>
  /** 道路下方的柔和陰影，令白色道路在淺色地面上不致消失。 */
  roadShadowTone: string
  /** 高架道路的邊緣色，用來分辨橋面與其下道路。 */
  bridgeEdgeTone: string
  /** 隧道內道路色：與地面相近的淡帶，不帶邊框與陰影。 */
  tunnelTone: string
  /** 遠距離隧道色（如與近距離不同），隨遠距離道路色一同漸變。 */
  tunnelFarTone?: string
  /** 導航路線及其邊框。 */
  routeTone: { fill: string; casing: string }
  /** 未選取的候選路線及其邊框。 */
  offeredTone: { fill: string; casing: string }
  /** 車道虛線色（灰色或深色路面之上）。 */
  laneDashTone: string
  /** 車道虛線色（淺色街道路面之上：白色會消失，改用灰米色）。 */
  laneDashPaleTone: string
  /** 行車線高亮可用帶色（綠色光暈，壓在藍線之下）。 */
  laneGuideTone: string
  /** 行車線高亮首選／專用帶色（加深一級）。 */
  laneGuideDeepTone: string
}

const THEMES: Record<Appearance, ThemeColors> = {
  // 淺色主題：壓低亮度的灰米色地面（避免駕駛室螢幕過曝）、較深天藍水體、綠色公園；
  // 街道用非純白並帶較深邊框，
  // 高速與幹線道路用灰色。遊戲內的鋪裝與淺色區域（停車場、加油站前庭、
  // 公司場地）用略深的灰，免得白色支路在其中消失。
  light: {
    landBase: '#ddd8cc',
    waterTone: '#6fc3e8',
    areaTones: ['#d2cec2', '#d2cec2', '#d0ccc0', '#9fca7d'],
    serviceGround: '#c9c3b4',
    buildingTone: '#cbc7ba',
    roadTones: {
      rail: { fill: '#aaa69c', casing: '#aaa69c' },
      minor: { fill: '#f7f4ec', casing: '#c9c2b2' },
      local: { fill: '#f7f4ec', casing: '#c9c2b2' },
      trunk: { fill: '#9fa3a8', casing: '#8f959c' },
      motorway: { fill: '#9fa3a8', casing: '#8f959c' },
    },
    // 道路陰影保留：白色道路在淺色地面上沒有陰影很難看清。
    roadShadowTone: 'rgb(50 42 25 / 0.42)',
    bridgeEdgeTone: '#8f959c',
    tunnelTone: '#cfc8b8',
    routeTone: { fill: '#1f6fe8', casing: '#124fae' },
    offeredTone: { fill: '#8fb4ec', casing: '#5f83bd' },
    laneDashTone: '#ffffff',
    laneDashPaleTone: '#a89f88',
    laneGuideTone: '#2fbf5a',
    laneGuideDeepTone: '#128a3e',
  },
  // 深色主題：石板藍地面、較淺的石板色建築、深藍水體、青綠公園；
  // 道路遠處為淺色線條、近處為比地面更深的帶狀，不帶陰影。
  dark: {
    landBase: '#374d64',
    waterTone: '#1b3479',
    areaTones: ['#33465c', '#3b5169', '#4d6785', '#005d5b'],
    serviceGround: '#2f3e52',
    buildingTone: '#455f7d',
    roadTones: {
      rail: { fill: '#56667e', casing: '#56667e' },
      minor: { fill: '#2e343f', casing: '#29303a' },
      local: { fill: '#2e343f', casing: '#29303a' },
      trunk: { fill: '#2e343f', casing: '#29303a' },
      motorway: { fill: '#2e343f', casing: '#29303a' },
    },
    roadTonesFar: {
      rail: { fill: '#56667e', casing: '#56667e' },
      minor: { fill: '#56667e', casing: '#334459' },
      local: { fill: '#63738b', casing: '#334459' },
      trunk: { fill: '#6d7e97', casing: '#334459' },
      motorway: { fill: '#7888a2', casing: '#334459' },
    },
    roadShadowTone: 'rgb(0 0 0 / 0)',
    bridgeEdgeTone: '#56667e',
    tunnelTone: '#334457',
    tunnelFarTone: '#56667e',
    routeTone: { fill: '#3d8bff', casing: '#1b4a96' },
    laneDashTone: '#e9eef6',
    laneDashPaleTone: '#e9eef6',
    laneGuideTone: '#34d399',
    laneGuideDeepTone: '#17a862',
    // 比地面亮，舊的灰藍色在石板色地面上會消失。
    offeredTone: { fill: '#7f9bcb', casing: '#45608f' },
  },
}

/** 指定主題的地面色，供頁面背景與地圖銜接。 */
export function groundColor(appearance: Appearance): string {
  return THEMES[appearance].landBase
}

/**
 * 路線最底圖層與其上一層的識別：以真實高度繪製的道路放在路線之下，
 * 路線本身則壓在其上。
 */
export const ROUTE_LOWEST_LAYER = 'route-casing'
export const OVER_ROUTE_LAYER = 'offered-casing'

// ---------------------------------------------------------------------------
// 顏色換算與對外提供的顏色查詢
// ---------------------------------------------------------------------------

type RgbTriple = [number, number, number]

/** 把十六進位色碼拆成三個正規化分量。 */
function hexToRgb(hex: string): RgbTriple {
  return [1, 3, 5].map((offset) => parseInt(hex.slice(offset, offset + 2), 16) / 255) as RgbTriple
}

/** 路線在各縮放下的螢幕寬度（像素）：略寬於高速公路，掃視時易認。 */
const ROUTE_SCREEN_WIDTHS: [zoom: number, pixels: number][] = [
  [9, 4],
  [13, 6],
  [15, 9],
  [16, 12],
  [17, 16],
  [18, 22],
  [20, 50],
]

/** 路線在指定縮放下的寬度（像素），與圖層實際繪製一致。 */
export function routeWidth(zoom: number): number {
  const nextIndex = ROUTE_SCREEN_WIDTHS.findIndex(([from]) => from > zoom)
  if (nextIndex <= 0)
    return (nextIndex === 0 ? ROUTE_SCREEN_WIDTHS[0] : ROUTE_SCREEN_WIDTHS[ROUTE_SCREEN_WIDTHS.length - 1])[1]
  const [[z0, w0], [z1, w1]] = [ROUTE_SCREEN_WIDTHS[nextIndex - 1], ROUTE_SCREEN_WIDTHS[nextIndex]]
  return w0 + ((w1 - w0) * (2 ** (zoom - z0) - 1)) / (2 ** (z1 - z0) - 1)
}

/** 路線的填充與邊框色。 */
export function routeColours(appearance: Appearance): { fill: RgbTriple; casing: RgbTriple } {
  const { routeTone } = THEMES[appearance]
  return { fill: hexToRgb(routeTone.fill), casing: hexToRgb(routeTone.casing) }
}

/** 立體建築（真實形狀繪製時）的顏色。 */
export function buildingColour(appearance: Appearance): RgbTriple {
  return hexToRgb(THEMES[appearance].buildingTone)
}

/** 平面建築的顏色，即遊戲深色區域色，與近旁平面建築一致。 */
export function flatBuildingColour(appearance: Appearance): RgbTriple {
  return hexToRgb(THEMES[appearance].areaTones[2])
}

/** 除鐵路外、以線條繪製的道路等級。 */
type PaintedRoadClass = Exclude<RoadClass, 'rail'>

/**
 * 遠距離道路色漸變為近距離道路色的縮放區間。深色主題下遠處是淺色線條、
 * 近處是深色帶狀，轉換發生在這段區間內。
 */
const FAR_TO_NEAR_ZOOMS = [15, 16] as const

/**
 * 以真實高度繪製的道路在指定縮放下的顏色：按其在資料中的種類排列，
 * 附水體色、水體向外延伸的像素數，以及道路側面色，全部與平面地圖一致。
 */
export function raisedColours(
  appearance: Appearance,
  zoom: number,
): { kinds: RgbTriple[]; water: RgbTriple; past: number; side: RgbTriple } {
  const theme = THEMES[appearance]
  const blend = Math.min(Math.max((zoom - FAR_TO_NEAR_ZOOMS[0]) / (FAR_TO_NEAR_ZOOMS[1] - FAR_TO_NEAR_ZOOMS[0]), 0), 1)
  const roadToneAtZoom = (roadClass: PaintedRoadClass): RgbTriple => {
    const near = hexToRgb(theme.roadTones[roadClass].fill)
    const far = theme.roadTonesFar ? hexToRgb(theme.roadTonesFar[roadClass].fill) : near
    return near.map((part, i) => far[i] + (part - far[i]) * blend) as RgbTriple
  }
  return {
    kinds: [
      roadToneAtZoom('minor'),
      roadToneAtZoom('local'),
      roadToneAtZoom('trunk'),
      roadToneAtZoom('motorway'),
      hexToRgb(theme.roadTones.rail.fill),
    ],
    water: hexToRgb(theme.waterTone),
    past: appearance === 'light' ? 7 : 2.5,
    side: hexToRgb(theme.bridgeEdgeTone),
  }
}

// ---------------------------------------------------------------------------
// 表達式小工具
// ---------------------------------------------------------------------------

/** 隨縮放線性插值的表達式；停靠點以「縮放、數值」成對傳入。 */
function zoomCurve(...stops: (number | string | ExpressionSpecification)[]): ExpressionSpecification {
  return ['interpolate', ['linear'], ['zoom'], ...stops] as ExpressionSpecification
}

/** 隨縮放指數插值的表達式，與地圖比例的變化方式一致。 */
function zoomCurveExponential(...stops: (number | ExpressionSpecification)[]): ExpressionSpecification {
  return ['interpolate', ['exponential', 2], ['zoom'], ...stops] as ExpressionSpecification
}

/** 路線寬度表達式，可額外加寬（邊框層用）。 */
function routeWidthExpression(extra: number): ExpressionSpecification {
  return zoomCurveExponential(...ROUTE_SCREEN_WIDTHS.flatMap(([zoom, pixels]) => [zoom, pixels + extra]))
}

/** 一條圓頭圓角的線圖層；可選的篩選條件放在版面設定之前。 */
function roundLineLayer(
  id: string,
  source: string,
  color: string | ExpressionSpecification,
  width: ExpressionSpecification,
  filter?: ExpressionSpecification,
): LayerSpecification {
  return {
    id,
    type: 'line',
    source,
    ...(filter ? { filter } : {}),
    layout: { 'line-cap': 'round', 'line-join': 'round' },
    paint: { 'line-color': color, 'line-width': width },
  }
}

// ---------------------------------------------------------------------------
// 道路顏色與寬度
// ---------------------------------------------------------------------------

/** 路段是否在隧道內，依瓦片標記判斷。 */
const IS_TUNNEL: ExpressionSpecification = ['==', ['coalesce', ['get', 'tunnel'], false], true]

/**
 * 某等級道路的填充或邊框色：有遠距離顏色時隨縮放漸變到近距離顏色；
 * 要求處理隧道時，隧道內改用隧道色（遠距離線條的邊框除外，保持原色）。
 * 隧道的選擇必須放在縮放曲線之內，因為縮放曲線只能是表達式最外層；
 * 若反過來包裹，整個樣式會被拒絕、地圖一片空白。
 */
function roadPaintColor(
  theme: ThemeColors,
  roadClass: RoadClass,
  part: 'fill' | 'casing',
  tunnels = false,
): string | ExpressionSpecification {
  const near = theme.roadTones[roadClass][part]
  const far = theme.roadTonesFar?.[roadClass][part]
  const withTunnel = (color: string, tunnel: string): string | ExpressionSpecification =>
    tunnels ? ['case', IS_TUNNEL, tunnel, color] : color
  if (!far || far === near) return withTunnel(near, theme.tunnelTone)
  const farTunnel = part === 'casing' ? far : (theme.tunnelFarTone ?? theme.tunnelTone)
  return zoomCurve(
    FAR_TO_NEAR_ZOOMS[0],
    withTunnel(far, farTunnel),
    FAR_TO_NEAR_ZOOMS[1],
    withTunnel(near, theme.tunnelTone),
  )
}

/**
 * 各等級典型道路在各縮放下的螢幕寬度（像素）。寬度按道路性質而非真實
 * 尺寸訂定，令路網掃視時層次分明；縮放之間由 MapLibre 指數插值。
 */
const CLASS_SCREEN_WIDTHS: Record<PaintedRoadClass, [zoom: number, pixels: number][]> = {
  motorway: [
    [10, 2],
    [13, 3.5],
    [15, 7],
    [16, 10],
    [17, 14],
    [18, 20],
    [20, 48],
  ],
  trunk: [
    [10, 1.5],
    [13, 3],
    [15, 6],
    [16, 8.5],
    [17, 12],
    [18, 17],
    [20, 40],
  ],
  local: [
    [10, 0.5],
    [13, 1.5],
    [15, 4.5],
    [16, 7],
    [17, 10],
    [18, 14],
    [20, 34],
  ],
  minor: [
    [10, 0.25],
    [13, 0.75],
    [15, 3],
    [16, 5],
    [17, 7.5],
    [18, 11],
    [20, 26],
  ],
}

/** 各等級典型道路的真實寬度（米），與資料產生端的定義一致。 */
const CLASS_TYPICAL_METRES: Record<PaintedRoadClass, number> = { motorway: 16, trunk: 12, local: 8, minor: 6 }

/**
 * 道路的螢幕寬度：以等級寬度為基礎，按實際車道寬度溫和調整（取平方根，
 * 令單車道匝道比主線纖細、路口多車道中段只略寬），但拉近後不得窄於
 * 真實寬度。額外像素供邊框層使用，可隨縮放變化。
 */
function roadScreenWidth(
  roadClass: PaintedRoadClass,
  extra: number | ((zoom: number) => number),
): DataDrivenPropertyValueSpecification<number> {
  const extraAt = typeof extra === 'number' ? () => extra : extra
  const laneFactor: ExpressionSpecification = [
    'min',
    1.2,
    ['max', 0.55, ['sqrt', ['/', ['get', 'width'], CLASS_TYPICAL_METRES[roadClass]]]],
  ]
  const stops = CLASS_SCREEN_WIDTHS[roadClass].flatMap(([zoom, pixels]) => [
    zoom,
    [
      '+',
      ['max', ['*', pixels, laneFactor], ['*', ['get', 'width'], pixelsPerMetre(zoom)]],
      extraAt(zoom),
    ] as ExpressionSpecification,
  ])
  return zoomCurveExponential(...stops)
}

// ---------------------------------------------------------------------------
// 建築與道路表面
// ---------------------------------------------------------------------------

/**
 * 立體建築：按高度升起（雨棚成為車道上方的屋頂），顏色與平面建築一致，
 * 牆面由光照著色。自指定縮放起淡入，位於路線與其上所有圖層之下。
 */
function raisedBuildingLayer(theme: ThemeColors): LayerSpecification {
  return {
    layout: { visibility: 'visible' },
    id: BUILDING_LAYER,
    type: 'fill-extrusion',
    source: MAP_SOURCE,
    'source-layer': 'building',
    minzoom: BUILDING_RISE_START,
    paint: {
      'fill-extrusion-color': theme.buildingTone,
      'fill-extrusion-height': ['get', 'height'],
      'fill-extrusion-base': ['get', 'base'],
      'fill-extrusion-opacity': zoomCurve(BUILDING_RISE_START, 0, BUILDING_RISE_START + 1, 1),
      'fill-extrusion-vertical-gradient': true,
    },
  }
}

/**
 * 貼地建築的平面輪廓，在關閉立體建築時顯示。離地升起的結構（例如加油站
 * 前庭上方的屋頂）不畫平面輪廓，免得遮住其下道路。
 */
function flatBuildingLayer(theme: ThemeColors): LayerSpecification {
  return {
    id: BUILDING_FLAT_LAYER,
    type: 'fill',
    source: MAP_SOURCE,
    'source-layer': 'building',
    minzoom: BUILDING_RISE_START,
    filter: ['<=', ['get', 'base'], 0],
    layout: { visibility: 'none' },
    paint: {
      'fill-color': theme.areaTones[2],
      'fill-opacity': zoomCurve(BUILDING_RISE_START, 0, BUILDING_RISE_START + 1, 1),
    },
  }
}

/** 道路表面按等級取色；有遠距離顏色時隨縮放漸變，與線條道路一致。 */
function surfaceRoadPaint(theme: ThemeColors, part: 'fill' | 'casing'): string | ExpressionSpecification {
  const byClass = (roads: ThemeColors['roadTones']): ExpressionSpecification => [
    'match',
    ['get', 'class'],
    'motorway',
    roads.motorway[part],
    'trunk',
    roads.trunk[part],
    'local',
    roads.local[part],
    roads.minor[part],
  ]
  if (!theme.roadTonesFar) return byClass(theme.roadTones)
  return zoomCurve(FAR_TO_NEAR_ZOOMS[0], byClass(theme.roadTonesFar), FAR_TO_NEAR_ZOOMS[1], byClass(theme.roadTones))
}

/** 道路已以真實高度繪製時，平面地圖上對應部分完全隱藏。 */
const HIDDEN_WHEN_RAISED: ExpressionSpecification = ['case', ['boolean', ['feature-state', 'raised'], false], 0, 1]

/**
 * 某一高架層次的道路表面：先鋪安靜地面，再畫道路邊框、最後填充，
 * 令道路與路口拼件之間不留接縫。地面以上只畫跨越他物的部分，邊緣
 * 採用瓦片本身的邊線，令高架路段在截斷處仍像同一條路延續下去。
 */
function surfaceLevelLayers(theme: ThemeColors, level: number): LayerSpecification[] {
  const nearFade = zoomCurve(FLAT_BUILDING_ZOOM - FLAT_BUILDING_FADE, 0, FLAT_BUILDING_ZOOM, 1)
  const atThisLevel: ExpressionSpecification = ['==', ['coalesce', ['get', 'level'], 0], level]
  const ofKind = (name: string): ExpressionSpecification => ['all', atThisLevel, ['==', ['get', 'kind'], name]]
  const suffix = level === 0 ? '' : `-${level}`
  const surfaceFill = (id: string, filter: ExpressionSpecification, paint: Record<string, unknown>, minzoom?: number) =>
    ({
      id: `${id}${suffix}`,
      type: 'fill',
      source: SURFACE_SOURCE,
      'source-layer': 'surface',
      filter,
      ...(minzoom === undefined ? {} : { minzoom }),
      paint,
    }) as LayerSpecification
  const roadKind = ofKind('road')
  if (level > 0) {
    return [
      surfaceFill('surface-quiet', ofKind('quiet'), {
        'fill-color': theme.areaTones[0],
        'fill-opacity': HIDDEN_WHEN_RAISED,
      }),
      {
        id: `surface-edge${suffix}`,
        type: 'line',
        source: SURFACE_SOURCE,
        'source-layer': 'surface_edge',
        filter: atThisLevel,
        layout: { 'line-join': 'round', 'line-cap': 'butt' },
        paint: {
          'line-color': theme.bridgeEdgeTone,
          'line-width': zoomCurve(14, 2, 18, 4),
          'line-opacity': HIDDEN_WHEN_RAISED,
        },
      },
      surfaceFill('surface-road', roadKind, {
        'fill-color': surfaceRoadPaint(theme, 'fill'),
        'fill-opacity': HIDDEN_WHEN_RAISED,
      }),
    ]
  }
  return [
    surfaceFill('surface-water', ofKind('water'), { 'fill-color': theme.waterTone, 'fill-antialias': true }),
    surfaceFill('surface-quiet', ofKind('quiet'), {
      'fill-color': theme.areaTones[0],
      'fill-opacity': HIDDEN_WHEN_RAISED,
    }),
    {
      id: 'surface-service',
      type: 'fill',
      source: SURFACE_SOURCE,
      'source-layer': 'service',
      paint: { 'fill-color': theme.serviceGround },
    },
    surfaceFill(
      'surface-building',
      ofKind('building'),
      { 'fill-color': theme.areaTones[2], 'fill-opacity': nearFade },
      FLAT_BUILDING_ZOOM - FLAT_BUILDING_FADE,
    ),
    surfaceFill('surface-rail', ofKind('rail'), {
      'fill-color': theme.roadTones.rail.fill,
      'fill-opacity': HIDDEN_WHEN_RAISED,
    }),
    surfaceFill('surface-tunnel', ofKind('tunnel'), {
      'fill-color': theme.tunnelFarTone
        ? zoomCurve(FAR_TO_NEAR_ZOOMS[0], theme.tunnelFarTone, FAR_TO_NEAR_ZOOMS[1], theme.tunnelTone)
        : theme.tunnelTone,
    }),
    {
      id: 'surface-road-shadow',
      type: 'line',
      source: SURFACE_SOURCE,
      'source-layer': 'surface',
      filter: roadKind,
      layout: { 'line-join': 'round' },
      paint: {
        'line-color': theme.roadShadowTone,
        'line-width': zoomCurve(13, 1, 15, 3, 17, 7),
        'line-blur': zoomCurve(13, 0.5, 15, 2, 17, 5),
        'line-translate': [0, 2],
        'line-translate-anchor': 'viewport',
        'line-opacity': HIDDEN_WHEN_RAISED,
      },
    },
    {
      id: 'surface-road-casing',
      type: 'line',
      source: SURFACE_SOURCE,
      'source-layer': 'surface',
      filter: roadKind,
      layout: { 'line-join': 'round' },
      paint: { 'line-color': surfaceRoadPaint(theme, 'casing'), 'line-width': 2, 'line-opacity': HIDDEN_WHEN_RAISED },
    },
    surfaceFill('surface-road', roadKind, {
      'fill-color': surfaceRoadPaint(theme, 'fill'),
      'fill-opacity': HIDDEN_WHEN_RAISED,
    }),
  ]
}

/**
 * 車道虛線開始顯示的縮放點：再遠時相鄰車道相隔不足兩像素，虛線只會
 * 糊成噪點。圖磚裏的虛線在 14 已寫入（主圖磚上限），樣式在此淡入。
 * 高速／幹線 15 起、市區 local／minor 推遲至 15.5，密集市區不糊；
 * 淡入與表面接手（15）錯開，避免四重轉場同刻閃爍。
 */
const LANE_DASH_MIN_ZOOM = 15
const LANE_DASH_LOCAL_MIN_ZOOM = 15.5

/**
 * 近看的車道虛線：同向車道之間的中線，位置由地圖建置時按車道中心
 * 推導（`lane_dash` 圖層），此處只定外觀。灰色與深色路面上用白色，
 * 淺色街道上改用灰米色，否則白線在近白路面消失。
 *
 * 虛線排在全部道路表面層次之上、路線之下：橋面上的虛線因此可見；
 * 代價是橋下道路的虛線在橋面範圍內亦會透出。圖磚的虛線不帶
 * 高架層次（level 只在表面圖磚），分層須改生成並遞增 builder，
 * 本版不做，列為已知限制。隧道虛線直接不畫：隧道上方道路透出
 * 最誤導，隧道內改靠路線與行車線高亮引導。
 */
function laneDashLayers(theme: ThemeColors): LayerSpecification[] {
  const notTunnel: ExpressionSpecification = ['!=', ['coalesce', ['get', 'tunnel'], false], true]
  const dash = (
    id: string,
    classes: string[],
    minzoom: number,
    color: string,
    width: ExpressionSpecification,
    opacity: ExpressionSpecification,
  ): LayerSpecification =>
    ({
      id,
      type: 'line',
      source: MAP_SOURCE,
      'source-layer': 'lane_dash',
      minzoom,
      filter: ['all', ['match', ['get', 'class'], classes, true, false], notTunnel],
      layout: { 'line-cap': 'butt', 'line-join': 'round' },
      paint: {
        'line-color': color,
        'line-width': width,
        'line-dasharray': [2.6, 2.2],
        'line-opacity': opacity,
      },
    }) as LayerSpecification
  return [
    dash(
      'lane-dash',
      ['motorway', 'trunk'],
      LANE_DASH_MIN_ZOOM,
      theme.laneDashTone,
      zoomCurve(15, 1.2, 16, 1.8, 17, 2.8, 18, 4.2),
      zoomCurve(LANE_DASH_MIN_ZOOM + 0.25, 0, LANE_DASH_MIN_ZOOM + 0.75, 0.95),
    ),
    dash(
      'lane-dash-local',
      ['local', 'minor'],
      LANE_DASH_LOCAL_MIN_ZOOM,
      theme.laneDashPaleTone,
      zoomCurve(15.5, 1.0, 16, 1.4, 17, 2.2, 18, 3.4),
      zoomCurve(LANE_DASH_LOCAL_MIN_ZOOM, 0, LANE_DASH_LOCAL_MIN_ZOOM + 0.5, 0.7),
    ),
  ]
}

/**
 * 遊戲的區域色塊。鋪裝與淺色區域只是場地或服務區的粗略輪廓（草地亦在
 * 其中）；有道路表面時，它們在精確表面接手之處淡出。
 */
function mapAreaLayers(theme: ThemeColors, over: boolean, surfaces: boolean): LayerSpecification[] {
  return theme.areaTones.map((color, index) => ({
    id: `area-${index}${over ? '-over' : ''}`,
    type: 'fill',
    source: MAP_SOURCE,
    'source-layer': 'area',
    filter: ['all', ['==', ['get', 'color'], index], ['==', ['get', 'over'], over]],
    ...(surfaces && index < 2 ? { maxzoom: SURFACE_TAKEOVER_ZOOM + LINE_FADE_SPAN } : {}),
    paint: {
      'fill-color': color,
      'fill-antialias': true,
      ...(surfaces && index < 2
        ? { 'fill-opacity': zoomCurve(SURFACE_TAKEOVER_ZOOM, 1, SURFACE_TAKEOVER_ZOOM + LINE_FADE_SPAN, 0) }
        : {}),
    },
  })) as LayerSpecification[]
}

// ---------------------------------------------------------------------------
// 道路線條（按高架層次）
// ---------------------------------------------------------------------------

/**
 * 道路繪製的層次数目，地面為第一層。跨越另一條路的路段（橋樑）畫在
 * 高一層，連陰影與邊框一併抬升。
 */
export const ROAD_LEVELS = 4

/** 全部道路：鐵路線在所有道路之下，其後逐層道路，地面層最先。 */
function allRoadLayers(
  theme: ThemeColors,
  surfaces: boolean,
): { rail: LayerSpecification; levels: LayerSpecification[][] } {
  const paintedClasses = ROAD_CLASSES.filter((c): c is PaintedRoadClass => c !== 'rail')
  const rail: LayerSpecification = {
    id: 'road-rail',
    type: 'line',
    source: MAP_SOURCE,
    'source-layer': 'road',
    filter: ['==', ['get', 'class'], 'rail'],
    paint: { 'line-color': theme.roadTones.rail.fill, 'line-width': 1.5, 'line-dasharray': [3, 2] },
  }
  const levels = Array.from({ length: ROAD_LEVELS }, (_, level) =>
    roadLevelLayers(theme, paintedClasses, level, surfaces),
  )
  return { rail, levels }
}

/**
 * 單一層次的道路：先陰影、再邊框、最後填充，每組內按等級由安靜到重要。
 * 隧道段用隧道色且不帶陰影，排在與其相連的露天路段之下。有道路表面時，
 * 線條在表面接手後淡出。
 */
function roadLevelLayers(
  theme: ThemeColors,
  roads: PaintedRoadClass[],
  level: number,
  surfaces: boolean,
): LayerSpecification[] {
  const classFilter = (roadClass: RoadClass): ExpressionSpecification => [
    'all',
    ['==', ['get', 'class'], roadClass],
    ['==', ['coalesce', ['get', 'level'], 0], level],
  ]
  const paintOf = (roadClass: RoadClass, part: 'fill' | 'casing') => roadPaintColor(theme, roadClass, part, true)
  const fadeStops = surfaces ? [SURFACE_TAKEOVER_ZOOM, 1, SURFACE_TAKEOVER_ZOOM + LINE_FADE_SPAN, 0] : []
  const faded = surfaces ? { 'line-opacity': zoomCurve(...fadeStops) } : {}
  const lineZoomLimit = surfaces ? { maxzoom: SURFACE_TAKEOVER_ZOOM + LINE_FADE_SPAN } : {}
  const suffix = level === 0 ? '' : `-${level}`
  // 高架路段在下方道路之上延續為同一條路：邊框與陰影在截斷處以平頭收尾，
  // 藏在圓頭之下，不會繞過下方道路形成一圈。
  const capStyle = level === 0 ? 'round' : 'butt'
  const tunnelSortKey = (): ExpressionSpecification => ['case', IS_TUNNEL, 0, 1]

  // 每條路下方的柔和陰影，略向螢幕下方偏移，營造浮起感；縮遠時幾乎
  // 不可見，免得整個路網糊成一片，街道層級起才完全顯現。
  const shadows: LayerSpecification[] = roads.map((roadClass) => ({
    id: `road-${roadClass}-shadow${suffix}`,
    type: 'line',
    source: MAP_SOURCE,
    'source-layer': 'road',
    ...lineZoomLimit,
    filter: ['all', classFilter(roadClass), ['!', IS_TUNNEL]],
    layout: { 'line-cap': capStyle, 'line-join': 'round' },
    paint: {
      'line-color': theme.roadShadowTone,
      'line-width': roadScreenWidth(roadClass, (zoom) => Math.min(7, Math.max(0, (zoom - 11) * 1.75))),
      'line-blur': zoomCurve(11, 0.5, 15, 5),
      'line-opacity': zoomCurve(9, 0, 12, 1, ...fadeStops),
      'line-translate': [0, 2],
      'line-translate-anchor': 'viewport',
    },
  }))
  // 同層所有邊框都在所有填充之下，路段與路口拼件才不會留接縫。
  const casings: LayerSpecification[] = roads.map((roadClass) => ({
    id: `road-${roadClass}-casing${suffix}`,
    type: 'line',
    source: MAP_SOURCE,
    'source-layer': 'road',
    ...lineZoomLimit,
    filter: classFilter(roadClass),
    layout: { 'line-cap': capStyle, 'line-join': 'round', 'line-sort-key': tunnelSortKey() },
    paint: { 'line-color': paintOf(roadClass, 'casing'), 'line-width': roadScreenWidth(roadClass, 2), ...faded },
  }))
  const fills: LayerSpecification[] = roads.map((roadClass) => ({
    id: `road-${roadClass}${suffix}`,
    type: 'line',
    source: MAP_SOURCE,
    'source-layer': 'road',
    ...lineZoomLimit,
    filter: classFilter(roadClass),
    layout: { 'line-cap': 'round', 'line-join': 'round', 'line-sort-key': tunnelSortKey() },
    paint: { 'line-color': paintOf(roadClass, 'fill'), 'line-width': roadScreenWidth(roadClass, 0), ...faded },
  }))
  return [...shadows, ...casings, ...fills]
}

// ---------------------------------------------------------------------------
// 地點圖示與路牌
// ---------------------------------------------------------------------------

/** 地點、公司與交通樞紐各自開始顯示的縮放點；瓦片中出現得略早。 */
const PLACE_SHOW_ZOOM = 12
const COMPANY_SHOW_ZOOM = 13
const TRANSIT_SHOW_ZOOM = 10

/**
 * 地點圖示：街道層級起顯示，公司因數量多而稍遲，渡輪碼頭、火車站與
 * 邊境關口因數量少且路線常經此而早得多。圖示保持直立不受地圖傾斜影響，
 * 徽章落在地點上、名稱在其旁，彼此不重疊；優先次序為碼頭與車站、車庫、
 * 經銷商、服務站、招聘與酒店及邊境與收費站、地磅、公司、加油與休息處。
 * 名稱放不下時只留徽章：先排帶名稱者，再把其餘徽章填入空位。
 */
function placeIconLayers(): LayerSpecification[] {
  // Yu 2026-12-23 設計原則：地圖上除城市名外一律圖標。設施／地點
  // 只顯示徽章圖標，不再把名稱烘進圖示；名稱在點選與面板清單確認。
  return [
    singlePlaceLayer('places-badges', placeIconExpression([], false)),
    ...routeTrafficLightLayers(),
    ...routeSpeedCameraLayers(),
  ]
}

/**
 * 地點圖示的名稱表達式，帶名稱或只有徽章。位於玩家擁有車庫城市的車庫
 * 是玩家的車庫，其餘為待售車庫，名稱取其待售名稱。
 */
function placeIconExpression(ownedGarages: string[], named: boolean): ExpressionSpecification {
  const isOwnedGarage: ExpressionSpecification = [
    'all',
    ['==', ['get', 'kind'], 'garage'],
    ['in', ['coalesce', ['get', 'city'], ''], ['literal', ownedGarages]],
  ]
  const isForSaleGarage: ExpressionSpecification = ['all', ['==', ['get', 'kind'], 'garage'], ['!', isOwnedGarage]]
  const kind: ExpressionSpecification = ['case', isForSaleGarage, 'garage-sale', ['get', 'kind']]
  const name: ExpressionSpecification = ['case', isForSaleGarage, ['get', 'sale_name'], ['get', 'name']]
  return ['concat', PLACE_ICON_PREFIX, kind, named ? ['case', ['to-boolean', name], ['concat', '|', name], ''] : '']
}

/** 依玩家擁有的車庫更新地點圖示，供即時套用到已載入的地圖。 */
export function placeImagesFor(ownedGarages: string[]): { layer: string; value: ExpressionSpecification }[] {
  return [{ layer: 'places-badges', value: placeIconExpression(ownedGarages, false) }]
}

/** 一層地點圖示，圖像名稱由上述表達式決定。 */
function singlePlaceLayer(id: string, image: ExpressionSpecification): LayerSpecification {
  return {
    id,
    type: 'symbol',
    source: MAP_SOURCE,
    'source-layer': 'place',
    minzoom: TRANSIT_SHOW_ZOOM,
    filter: [
      'all',
      ['!=', ['get', 'kind'], 'traffic-light'],
      [
        'match',
        ['get', 'kind'],
        ['ferry', 'train', 'border'],
        true,
        'company',
        ['>=', ['zoom'], COMPANY_SHOW_ZOOM],
        ['>=', ['zoom'], PLACE_SHOW_ZOOM],
      ],
    ],
    layout: {
      'icon-image': image,
      // 徽章壓在地點上，名稱在其右。
      'icon-anchor': 'left',
      'icon-offset': [-(SHADOW_ROOM + PLACE_ICON_SIZE / 2), 0],
      // Yu 2026-12-23 駕駛室實機：圖標再大一級。徽章基準 50px，
      // 縮放 10 約 43px、12 約 53px、15 約 68px、18 約 75px；
      // 遠看仍收斂避免擠擁，近看夠大可辨。碰撞避讓沿用引擎
      // 預設（不允許重疊＋sort-key 優先次序），放大後密集處
      // 低優先徽章自動隱藏，不互相遮蓋。
      'icon-size': zoomCurve(TRANSIT_SHOW_ZOOM, 0.85, PLACE_SHOW_ZOOM, 1.05, 15, 1.35, 18, 1.5),
      'icon-padding': 5,
      'icon-pitch-alignment': 'viewport',
      'icon-rotation-alignment': 'viewport',
      'symbol-sort-key': [
        'match',
        ['get', 'kind'],
        ['ferry', 'train'],
        0,
        'garage',
        1,
        'dealer',
        2,
        'service',
        3,
        ['recruitment', 'hotel', 'border', 'toll'],
        4,
        'weigh',
        5,
        'company',
        6,
        'parking',
        8,
        // 紅綠燈最不優先：密集路口先讓設施徽章，燈圖標填空位。
        'traffic-light',
        9,
        7,
      ],
    },
  }
}

/**
 * 沿途紅綠燈（高德式）：膠囊釘在藍色路線穿過停車線處，引線連到
 * 側邊距離徽章。數據由 liveMap 寫入 TRAFFIC_LIGHT_SOURCE（feature
 * kind 分 leader／light／badge），無路線時來源為空、全不顯示。
 * 膠囊沿用自家橫膠囊圖標，中心錨點正壓路線；徽章圖像由 liveMap
 * 按距離文字即時繪製（image 屬性），字體夠大供車機小屏幕。
 */
function routeTrafficLightLayers(): LayerSpecification[] {
  return [
    {
      id: 'traffic-light-leaders',
      type: 'line',
      source: TRAFFIC_LIGHT_SOURCE,
      filter: ['==', ['get', 'kind'], 'leader'],
      layout: { 'line-cap': 'round' },
      paint: { 'line-color': '#5a6b72', 'line-width': 3, 'line-opacity': 0.9 },
    },
    {
      id: 'traffic-lights',
      type: 'symbol',
      source: TRAFFIC_LIGHT_SOURCE,
      filter: ['==', ['get', 'kind'], 'light'],
      layout: {
        'icon-image': `${PLACE_ICON_PREFIX}traffic-light`,
        'icon-anchor': 'center',
        // 膠囊基準 72×34px；沿途只畫前方幾顆，不必收細避讓，
        // 駕駛縮放下約 59–76px 寬、三圓可讀。
        'icon-size': zoomCurve(PLACE_SHOW_ZOOM, 0.72, 14, 0.9, 15, 1.05, 18, 1.2),
        'icon-allow-overlap': true,
        'icon-ignore-placement': true,
        'icon-pitch-alignment': 'viewport',
        'icon-rotation-alignment': 'viewport',
      },
    },
    {
      id: 'traffic-light-badges',
      type: 'symbol',
      source: TRAFFIC_LIGHT_SOURCE,
      filter: ['==', ['get', 'kind'], 'badge'],
      layout: {
        'icon-image': ['get', 'image'],
        'icon-anchor': 'center',
        'icon-size': 1,
        'icon-allow-overlap': true,
        'icon-ignore-placement': true,
        'icon-pitch-alignment': 'viewport',
        'icon-rotation-alignment': 'viewport',
      },
    },
  ]
}

/** 沿途測速：自家三角警告牌釘路線，引線連距離徽章；無路線來源為空。
 * 渲染審視（2026-12-26）：不設 minzoom、圖標尺寸由縮放 9 起算
 * （跟隨縮放低於地點顯示級別時三角牌仍可見）、sort-key 負值
 * 壓在地點徽章之上，算出大於 0 必須畫得出。 */
function routeSpeedCameraLayers(): LayerSpecification[] {
  return [
    {
      id: 'speed-camera-leaders', type: 'line', source: SPEED_CAMERA_SOURCE,
      filter: ['==', ['get', 'kind'], 'leader'], layout: { 'line-cap': 'round' },
      paint: { 'line-color': '#8a5a12', 'line-width': 3, 'line-opacity': 0.9 },
    },
    {
      id: 'speed-cameras', type: 'symbol', source: SPEED_CAMERA_SOURCE,
      filter: ['==', ['get', 'kind'], 'camera'],
      layout: {
        'icon-image': 'yestplay-speed-camera', 'icon-anchor': 'center',
        'icon-size': zoomCurve(9, 0.72, 12, 0.84, 15, 0.98, 18, 1.08), 'symbol-sort-key': -2,
        'icon-allow-overlap': true, 'icon-ignore-placement': true,
        'icon-pitch-alignment': 'viewport', 'icon-rotation-alignment': 'viewport',
      },
    },
    {
      id: 'speed-camera-badges', type: 'symbol', source: SPEED_CAMERA_SOURCE,
      filter: ['==', ['get', 'kind'], 'badge'],
      layout: {
        'icon-image': ['get', 'image'], 'icon-anchor': 'center', 'icon-size': 1, 'symbol-sort-key': -1,
        'icon-allow-overlap': true, 'icon-ignore-placement': true,
        'icon-pitch-alignment': 'viewport', 'icon-rotation-alignment': 'viewport',
      },
    },
  ]
}

/** 道路編號牌的圖集識別，以及開始顯示的縮放點（瓦片中略早出現）。 */
const SIGN_SPRITE_ID = 'signs'
const SIGN_SHOW_ZOOM = 10

/**
 * 道路編號牌，按遊戲自身的牌面樣式（各國不同）：保持直立，隨拉近略為
 * 放大，位於地點之下，彼此不重疊。
 */
function roadSignLayer(): LayerSpecification {
  return {
    id: 'road-signs',
    type: 'symbol',
    source: MAP_SOURCE,
    'source-layer': 'sign',
    minzoom: SIGN_SHOW_ZOOM,
    layout: {
      'icon-image': ['concat', `${SIGN_SPRITE_ID}:`, ['get', 'sign']],
      'icon-size': zoomCurve(SIGN_SHOW_ZOOM, 0.9, 15, 1.25),
      'icon-padding': 3,
      'icon-pitch-alignment': 'viewport',
      'icon-rotation-alignment': 'viewport',
    },
  }
}

/** 禁止進入標誌開始顯示的縮放點（瓦片中略早出現）。 */
const NO_ENTRY_SHOW_ZOOM = 15

/**
 * 禁止進入標誌，立於遊戲自身地圖未收錄的道路入口：保持直立，位於地點
 * 與道路編號牌之下，彼此不重疊。
 */
function noEntrySignLayer(): LayerSpecification {
  return {
    id: 'no-entry',
    type: 'symbol',
    source: MAP_SOURCE,
    'source-layer': 'no_entry',
    minzoom: NO_ENTRY_SHOW_ZOOM,
    layout: {
      'icon-image': NO_ENTRY_ICON,
      'icon-size': zoomCurve(NO_ENTRY_SHOW_ZOOM, 0.6, 18, 0.85),
      'icon-padding': 2,
      'icon-pitch-alignment': 'viewport',
      'icon-rotation-alignment': 'viewport',
    },
  }
}

// ---------------------------------------------------------------------------
// 路線、候選路線、交通與其他玩家
// ---------------------------------------------------------------------------

/**
 * 導航路線來源：貨車所在路段的部分（隨行駛重繪）與其餘部分，
 * 均為即時填入的 GeoJSON 線條。
 */
export const ROUTE_SOURCE = 'yestplay-route'
/** 行車線高亮來源：可用車道帶中心線，即時填入的 GeoJSON。 */
export const LANE_GUIDE_SOURCE = 'yestplay-lane-guide'
export const ROUTE_HEAD_SOURCE = 'yestplay-route-head'
/** 出發前提供的候選路線來源，線條帶是否已選取的標記。 */
export const OFFERED_SOURCE = 'yestplay-offered'
/** 預覽路線上的交通狀況來源，線條帶緩慢或擠塞的等級標記。 */
export const TRAFFIC_SOURCE = 'yestplay-traffic'
/** 其他玩家的貨車位置來源，為點資料。 */
export const PLAYERS_SOURCE = 'yestplay-players'

/** 尚無路線時的空資料。 */
const EMPTY_LINE_DATA: GeoJSONSourceSpecification['data'] = { type: 'FeatureCollection', features: [] }

/** 預覽路線上的交通：緩慢為黃、擠塞為紅，深淺主題一致。 */
function trafficLineLayers(): LayerSpecification[] {
  return [
    roundLineLayer(
      'traffic',
      TRAFFIC_SOURCE,
      ['match', ['get', 'level'], 'jammed', '#ff3b30', '#ffcc00'] as ExpressionSpecification,
      routeWidthExpression(0),
    ),
  ]
}

/**
 * 其他玩家的貨車：藍色小點配白邊，半透明以免遮住其下內容，深淺主題
 * 一致，位於道路編號牌與地點之下。
 */
function playerDotLayers(): LayerSpecification[] {
  return [
    {
      id: 'players',
      type: 'circle',
      source: PLAYERS_SOURCE,
      paint: {
        'circle-radius': zoomCurve(9, 2.5, 13, 4, 16, 6, 18, 9),
        'circle-color': '#0a84ff',
        'circle-opacity': 0.7,
        'circle-stroke-color': '#ffffff',
        'circle-stroke-opacity': 0.7,
        'circle-stroke-width': zoomCurve(9, 1, 16, 2),
      },
    },
  ]
}

/**
 * 行車線高亮：可用車道帶以綠色光暈壓在藍線之下、虛線之上，首選／
 * 專用帶加深。帶寬按螢幕像素訂（比路線寬一截）：真實車道寬在
 * 跟隨縮放下只有數像素，照真寬畫會被藍線完全蓋住；多條可用帶的
 * 光暈自然併成一條綠色走廊，出口側／直行側一眼可分。
 */
function laneGuideLayers(theme: ThemeColors): LayerSpecification[] {
  // 光暈額外寬度隨 zoom 收窄：遠看要寬才認得出走廊，近看車道
  // 本身已分得開，太寬會蓋住相鄰車道與虛線。14 起淡入，不在
  // minzoom 邊界整條彈出（箭頭退場遲滯與此配合，見 liveMap）。
  const haloWidth = (extraFar: number, extraNear: number): ExpressionSpecification =>
    zoomCurveExponential(
      14,
      routeWidth(14) + extraFar,
      15,
      routeWidth(15) + extraFar * 0.8,
      16,
      routeWidth(16) + extraNear * 1.4,
      17,
      routeWidth(17) + extraNear,
      18,
      routeWidth(18) + extraNear * 0.8,
    )
  const guide = (
    id: string,
    color: string,
    extraFar: number,
    extraNear: number,
    opacity: number,
    deep: boolean,
  ): LayerSpecification =>
    ({
      id,
      type: 'line',
      source: LANE_GUIDE_SOURCE,
      minzoom: 14,
      ...(deep
        ? {
            filter: [
              'any',
              ['==', ['get', 'preferred'], true],
              ['==', ['get', 'dedicated'], true],
            ] as ExpressionSpecification,
          }
        : {}),
      layout: { 'line-cap': 'round', 'line-join': 'round' },
      paint: {
        'line-color': color,
        'line-width': haloWidth(extraFar, extraNear),
        'line-opacity': zoomCurve(14, 0, 14.6, opacity),
      },
    }) as LayerSpecification
  return [
    guide('lane-guide', theme.laneGuideTone, 12, 5, 0.55, false),
    guide('lane-guide-deep', theme.laneGuideDeepTone, 6, 3, 0.85, true),
  ]
}

/** 候選路線：未選取者淡色，已選取者以路線藍色壓在其上。 */
function offeredRouteLayers(theme: ThemeColors): LayerSpecification[] {
  const candidate = (id: string, picked: boolean, color: string, extra: number): LayerSpecification =>
    roundLineLayer(id, OFFERED_SOURCE, color, routeWidthExpression(extra), [
      '==',
      ['get', 'picked'],
      picked,
    ] as ExpressionSpecification)
  return [
    candidate('offered-casing', false, theme.offeredTone.casing, 4),
    candidate('offered', false, theme.offeredTone.fill, 0),
    candidate('offered-picked-casing', true, theme.routeTone.casing, 4),
    candidate('offered-picked', true, theme.routeTone.fill, 0),
  ]
}

/**
 * 導航路線：藍色線身配深色邊框，壓在所有道路與橋樑之上不被截斷，
 * 位於道路編號牌與地點之下。兩段邊框都在兩段填充之下，接縫不露痕。
 */
function routeLineLayers(theme: ThemeColors): LayerSpecification[] {
  return [
    roundLineLayer('route-casing', ROUTE_SOURCE, theme.routeTone.casing, routeWidthExpression(4)),
    roundLineLayer('route-head-casing', ROUTE_HEAD_SOURCE, theme.routeTone.casing, routeWidthExpression(4)),
    roundLineLayer('route', ROUTE_SOURCE, theme.routeTone.fill, routeWidthExpression(0)),
    roundLineLayer('route-head', ROUTE_HEAD_SOURCE, theme.routeTone.fill, routeWidthExpression(0)),
  ]
}

// ---------------------------------------------------------------------------
// 樣式組裝與即時換色
// ---------------------------------------------------------------------------

/** 依地圖資料建立全部來源；插入次序與圖層引用保持一致。 */
function buildSources(data: MapData): StyleSpecification['sources'] {
  return {
    [MAP_SOURCE]: {
      type: 'vector',
      tiles: [data.tiles],
      minzoom: data.minzoom,
      maxzoom: data.maxzoom,
      bounds: data.bounds,
    },
    ...(data.surfaces
      ? {
          [SURFACE_SOURCE]: {
            type: 'vector',
            tiles: [data.surfaces],
            minzoom: SURFACE_TILE_MIN_ZOOM,
            maxzoom: SURFACE_TILE_MAX_ZOOM,
            bounds: data.bounds,
          },
        }
      : {}),
    [OUTSIDE_SEA_SOURCE]: { type: 'geojson', data: outsideSeaFrame(data.world?.bounds ?? data.bounds) },
    ...(data.world ? { [WORLD_PICTURE_SOURCE]: { type: 'geojson' as const, data: data.world.url } } : {}),
    [ROUTE_SOURCE]: { type: 'geojson', data: EMPTY_LINE_DATA },
    [LANE_GUIDE_SOURCE]: { type: 'geojson', data: EMPTY_LINE_DATA },
    [ROUTE_HEAD_SOURCE]: { type: 'geojson', data: EMPTY_LINE_DATA },
    [OFFERED_SOURCE]: { type: 'geojson', data: EMPTY_LINE_DATA },
    [TRAFFIC_SOURCE]: { type: 'geojson', data: EMPTY_LINE_DATA },
    [PLAYERS_SOURCE]: { type: 'geojson', data: EMPTY_LINE_DATA },
    // 沿途紅綠燈動態來源：初始為空，liveMap 有路線時逐幀寫入。
    [TRAFFIC_LIGHT_SOURCE]: { type: 'geojson', data: EMPTY_LINE_DATA },
    [SPEED_CAMERA_SOURCE]: { type: 'geojson', data: EMPTY_LINE_DATA },
  }
}

/**
 * 地圖樣式，繪製指定資料的瓦片。資料為空時不設來源，只供讀取繪製
 * 屬性之用（可指定是否按有道路表面的地圖計算）。
 */
export function mapStyle(
  appearance: Appearance,
  data: MapData | null,
  surfaces = Boolean(data?.surfaces),
): StyleSpecification {
  const theme = THEMES[appearance]
  const roads = allRoadLayers(theme, surfaces)
  const [groundLevel, ...raisedLevels] = roads.levels
  return {
    version: 8,
    transition: TRANSITION,
    light: BUILDING_LIGHTING,
    // 遊戲自身的道路編號牌圖集。
    ...(data?.signs ? { sprite: [{ id: SIGN_SPRITE_ID, url: data.signs }] } : {}),
    sources: data ? buildSources(data) : {},
    layers: [
      // 尚未載入任何資料之處顯示平地色而非海色：瓦片在途不等於外海。
      { id: 'ground', type: 'background', paint: { 'background-color': theme.landBase } },
      { id: 'beyond', type: 'fill', source: OUTSIDE_SEA_SOURCE, paint: { 'fill-color': theme.waterTone } },
      ...(data?.world
        ? [
            {
              id: 'world-sea',
              type: 'fill' as const,
              source: WORLD_PICTURE_SOURCE,
              paint: { 'fill-color': theme.waterTone },
            },
          ]
        : []),
      {
        id: 'sea',
        type: 'fill',
        source: MAP_SOURCE,
        'source-layer': 'sea',
        paint: { 'fill-color': theme.waterTone, 'fill-antialias': false },
      },
      {
        id: 'land',
        type: 'fill',
        source: MAP_SOURCE,
        'source-layer': 'land',
        paint: { 'fill-color': theme.landBase, 'fill-antialias': true },
      },
      {
        id: 'water',
        type: 'fill',
        source: MAP_SOURCE,
        'source-layer': 'water',
        paint: { 'fill-color': theme.waterTone, 'fill-antialias': true },
      },
      ...mapAreaLayers(theme, false, surfaces),
      roads.rail,
      ...groundLevel,
      ...(data?.surfaces ? surfaceLevelLayers(theme, 0) : []),
      ...mapAreaLayers(theme, true, surfaces),
      // 每層高架道路壓在所有較低層次之上。
      ...raisedLevels.flatMap((level, index) => [
        ...level,
        ...(data?.surfaces ? surfaceLevelLayers(theme, index + 1) : []),
      ]),
      ...laneDashLayers(theme),
      // 其上：平面道路藏在跨越它的結構之下，路下結構亦止於路邊。
      flatBuildingLayer(theme),
      raisedBuildingLayer(theme),
      ...laneGuideLayers(theme),
      ...routeLineLayers(theme),
      ...(data ? [...offeredRouteLayers(theme), ...trafficLineLayers(), ...playerDotLayers()] : []),
      noEntrySignLayer(),
      roadSignLayer(),
      ...placeIconLayers(),
    ],
  }
}

/** 指定主題的全部繪製屬性，供即時重設已載入地圖的配色。 */
export function paintFor(
  appearance: Appearance,
  surfaces = true,
): { layer: string; property: string; value: unknown }[] {
  // 連同只有帶資料地圖才有的圖層（候選路線、交通、其他玩家）一併處理，
  // 否則它們會保留地圖建立時的配色。
  const theme = THEMES[appearance]
  const layers = [
    ...mapStyle(appearance, null, surfaces).layers,
    ...(surfaces ? Array.from({ length: ROAD_LEVELS }, (_, level) => surfaceLevelLayers(theme, level)).flat() : []),
    ...offeredRouteLayers(theme),
    ...trafficLineLayers(),
    ...playerDotLayers(),
  ]
  return layers.flatMap((layer) =>
    Object.entries(('paint' in layer ? layer.paint : undefined) ?? {}).map(([property, value]) => ({
      layer: layer.id,
      property,
      value,
    })),
  )
}

/** 配色切換即時生效，不作漸變：整個畫面在主題切換時一併交叉淡化。 */
export const TRANSITION = { duration: 0, delay: 0 }
