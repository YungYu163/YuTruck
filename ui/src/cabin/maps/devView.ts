import maplibregl from 'maplibre-gl'
import 'maplibre-gl/dist/maplibre-gl.css'
import { buildingMeshes } from './buildingMeshes'
import { loadMapData } from './mapData'
import { NO_ENTRY_ICON, drawNoEntry } from './placeIcons'
import { METRES_PER_DEGREE } from './projection'
import { raisedRoads } from './raisedRoads'
import { mapStyle } from './style'
import { addSeaProtocol } from './seaTiles'

/**
 * 開發專用的地圖頁（dev-map.html），用來查看某個地點：
 * 網址參數如 `?at=<x>,<z>&zoom=17&look=dark&pitch=0&bearing=0`，
 * x、z 為遊戲米數。地圖本體掛在 `window.westplayMap`，方便在主控台查看。
 */

const params = new URLSearchParams(location.search)
const [startX, startZ] = (params.get('at') ?? '0,0').split(',').map(Number)

/** 參數指定的明暗外觀：只有寫明 light 才用淺色，其餘一律深色。 */
function requestedLook(): 'light' | 'dark' {
  return params.get('look') === 'light' ? 'light' : 'dark'
}

/** 遊戲座標（米）換成地圖經緯度：經度取 x，緯度取 z 的相反數。 */
function toLngLat(gameX: number, gameZ: number): [number, number] {
  return [gameX / METRES_PER_DEGREE, -gameZ / METRES_PER_DEGREE]
}

/** 把一層疊加圖層（高架道路或建築模型）掛上地圖：每幀渲染時更新，
 * 並掛到 window 上方便查看。 */
function attachOverlay<T extends { update: (now: number) => void }>(
  map: maplibregl.Map,
  create: () => T,
  windowKey: string,
): void {
  const overlay = create()
  map.on('render', () => overlay.update(performance.now()))
  Object.assign(window, { [windowKey]: overlay })
}

void loadMapData().then((data) => {
  if (!data) return
  addSeaProtocol(maplibregl)
  const map = new maplibregl.Map({
    container: 'map',
    style: mapStyle(requestedLook(), data),
    center: toLngLat(startX, startZ),
    zoom: Number(params.get('zoom') ?? 17),
    pitch: Number(params.get('pitch') ?? 0),
    bearing: Number(params.get('bearing') ?? 0),
    maxZoom: 21,
    attributionControl: false,
    fadeDuration: 0,
    canvasContextAttributes: { antialias: true, preserveDrawingBuffer: true },
  })

  if (data.raised) {
    const look = requestedLook()
    const raised = data.raised
    attachOverlay(map, () => raisedRoads(map, raised, () => look), 'westplayRaised')
  }
  if (data.meshes) {
    const look = requestedLook()
    const meshes = data.meshes
    attachOverlay(map, () => buildingMeshes(map, meshes, () => look), 'westplayMeshes')
  }

  // 禁行標誌圖示按需即時繪製補上（按裝置像素比，免得模糊）。
  map.on('styleimagemissing', ({ id }: { id: string }) => {
    if (id === NO_ENTRY_ICON && !map.hasImage(id)) {
      map.addImage(id, drawNoEntry(window.devicePixelRatio || 1), { pixelRatio: window.devicePixelRatio || 1 })
    }
  })

  // 隱藏分頁裏的頁面拿不到動畫幀：跳去某地點時，親手逐輪重繪，
  // 直至圖磚載入為止。
  const go = async (gameX: number, gameZ: number, zoom: number) => {
    map.jumpTo({ center: toLngLat(gameX, gameZ), zoom })
    for (let round = 0; round < 10; round++) {
      map.redraw()
      await new Promise((done) => setTimeout(done, 200))
    }
    map.redraw()
  }
  Object.assign(window, { westplayMap: map, westplayGo: go })
})
