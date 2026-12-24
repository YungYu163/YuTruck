import { useEffect, useState } from 'react'
import { create } from 'zustand'
import { isInHost } from '../../shared/host'
import { loadSeaTiles, seaTilesUrl } from './seaTiles'

/**
 * 地圖資料的入口：主機依玩家目前檔案建好的向量磚塊與清單（map.json），
 * 內含縮放範圍、邊界、起始中心與地名標籤，全部來自玩家自己的遊戲檔案。
 *
 * 主機以訊息告知地圖資料夾名稱，檔案經 https://yestplay.maps/ 提供；
 * 換檔案（換地圖或地圖模組）便換資料夾，未建好地圖前則不告知。
 * 一般瀏覽器開發環境改讀 public/dev-map/ 的匯出副本（不隨產品出貨）。
 */
const DEV_MAP = '/dev-map'
const MAPS = 'https://yestplay.maps'

export interface MapLabel {
  /** 地點本身的名稱，用當地語言與文字。 */
  name: string
  /** 玩家語言（遊戲語言）的名稱，與原名不同時才有。 */
  localized?: string
  kind: string
  /** 經度、緯度 */
  at: [number, number]
  /** 人口：標籤重疊時大地方優先（0 代表未提供）。 */
  population: number
}

export interface MapData {
  /** 磚塊位址，含 {z}/{x}/{y} 佔位符。 */
  tiles: string
  /** 地面層磚塊位址（含 {z}/{x}/{y}）：近距離看到的道路與路旁地物；
   * 較舊的地圖未建此層，為 `null`。 */
  surfaces: string | null
  /** 依真實高度呈現的道路資料夾；較舊的地圖為 `null`。 */
  raised: string | null
  /** 依真實形狀呈現的建築資料夾；較舊的地圖為 `null`。 */
  meshes: string | null
  /** 道路編號牌的圖集位址（不含 `.png`／`.json`），沒有時為 `null`。 */
  signs: string | null
  minzoom: number
  maxzoom: number
  /** 西、南、東、北 */
  bounds: [number, number, number, number]
  /** 遊戲自帶的世界圖：GeoJSON 檔案位址（其海洋）、所在範圍，
   * 以及陸地被截斷的位置（各為西、南、東、北；該邊未截斷為 `null`，
   * 海洋延續下去）；`null` 代表地圖四周皆是海洋。 */
  world: {
    url: string
    bounds: [number, number, number, number]
    cut: [number | null, number | null, number | null, number | null]
  } | null
  /** 無貨車可跟隨時地圖的起始位置（經度、緯度）。 */
  centre: [number, number]
  labels: MapLabel[]
  /** 可導航前往的地點檔案位址，沒有時為 `null`。 */
  places: string | null
  /** 紅綠燈位置檔案位址，沒有時為 `null`（舊地圖未匯出此層）。 */
  trafficLights: string | null
  /** 各地區所屬國家與時區的檔案位址，沒有時為 `null`（舊地圖未讀取）。 */
  countries: string | null
  /** 城市之間的地圖比例（遊戲世界比 GPS 距離小多少倍）：用地圖自帶的值，
   * 舊地圖未讀取時用 ETS2 的值。 */
  scale: number
  /** 地圖數據的 builder 版本（清單 source.builder）；舊清單未記時為 `null`。
   * 紅綠燈自檢以此與 UI 期望版本握手，對不上提示重建，不靜默消失。 */
  builder?: number | null
}

/** 鏡頭可越出地圖邊界的度數（每度約 111 公里，約最寬縮放的一屏半）：
 * 外海可以延續，但不能無限延伸。 */
const SEA_REACH = 1

/**
 * 鏡頭可到達的範圍（西、南、東、北）：地圖邊界外加 `SEA_REACH`，
 * 但不越過遊戲世界圖截斷陸地的位置——截斷以外一無所知，
 * 畫下去只會變成無邊際的陸地。
 */
export function cameraBounds(data: Pick<MapData, 'bounds' | 'world'>): [[number, number], [number, number]] {
  const [west, south, east, north] = data.bounds
  const cut = data.world?.cut
  const clampLow = (edge: number, limit: number | null | undefined) => Math.max(edge - SEA_REACH, limit ?? -Infinity)
  const clampHigh = (edge: number, limit: number | null | undefined) => Math.min(edge + SEA_REACH, limit ?? Infinity)
  return [
    [clampLow(west, cut?.[0]), clampLow(south, cut?.[1])],
    [clampHigh(east, cut?.[2]), clampHigh(north, cut?.[3])],
  ]
}

/** ETS2 城市之間的地圖比例：地圖未自帶比例時的預設。 */
const ETS2_SCALE = 19

interface MapFolderState {
  /** 地圖資料夾的絕對位址（磚塊由 MapLibre 的 worker 抓取）；
   * `null` 為沒有地圖，`undefined` 為主機尚未告知。 */
  base: string | null | undefined
  /** 該地圖的建置編號（重建後資料夾不變，靠此分辨新舊）。 */
  built: number | null
}

/** 起始狀態：在主機內等主機告知；瀏覽器用開發地圖；其餘環境（測試）沒有地圖。 */
function initialBase(): string | null | undefined {
  if (typeof window === 'undefined') return null
  return isInHost() ? undefined : `${location.origin}${DEV_MAP}`
}

const useMapFolder = create<MapFolderState>()(() => ({
  base: initialBase(),
  built: null,
}))

/** 主機告知地圖資料夾名稱與建置編號（`null` 為沒有地圖）。 */
export function receiveMapFolder(folder: string | null, built: number | null): void {
  useMapFolder.setState({
    base: folder ? `${MAPS}/${encodeURIComponent(folder)}` : null,
    built,
  })
}

/** 新手引導的示範直接指定地圖位址（由 companion 提供，不經主機）。 */
export function showMapAt(base: string | null, built: number | null): void {
  useMapFolder.setState({ base, built })
}

// 每個建置版本只載入一次，key 為位址加建置編號。
const loading = new Map<string, Promise<MapData | null>>()

const isFiniteList = (value: unknown, length: number): boolean =>
  Array.isArray(value) && value.length === length && value.every((each) => Number.isFinite(each))
const finitePair = (value: unknown): value is [number, number] => isFiniteList(value, 2)
const finiteQuad = (value: unknown): value is [number, number, number, number] => isFiniteList(value, 4)

/** 選填的檔案名稱：缺席或 `null` 可以，有值就必須是非空字串。 */
const optionalName = (value: unknown): boolean =>
  value === undefined || value === null || (typeof value === 'string' && value !== '')

/** 世界圖欄位：缺席或 `null` 可以；有值時檔案名、範圍與截斷邊都要合形。 */
function worldShapeOk(world: unknown): boolean {
  if (world === undefined || world === null) return true
  if (typeof world !== 'object') return false
  const { file, bounds, cut } = world as {
    file?: unknown
    bounds?: unknown
    cut?: unknown
  }
  if (typeof file !== 'string' || !finiteQuad(bounds)) return false
  return (
    cut === undefined ||
    (Array.isArray(cut) && cut.length === 4 && cut.every((side: unknown) => side === null || Number.isFinite(side)))
  )
}

/**
 * 清單是否齊備到地圖畫得出來；不齊就當載入失敗，不讓畫面崩潰。
 * 選填欄位若有值，形狀必須符合讀取端的預期：寫到一半的清單
 * （建置程式還在寫）要判定失敗並重試，不能讓信任 `labels` 是清單、
 * `scale` 可作除數的畫面直接出錯。
 */
// eslint-disable-next-line @typescript-eslint/no-explicit-any
export function validManifest(manifest: any): boolean {
  if (manifest === null || typeof manifest !== 'object') return false

  const zoomOk =
    Number.isFinite(manifest.minzoom) &&
    Number.isFinite(manifest.maxzoom) &&
    manifest.minzoom >= 0 &&
    manifest.maxzoom >= manifest.minzoom &&
    manifest.maxzoom <= 30

  const boundsOk =
    finiteQuad(manifest.bounds) &&
    manifest.bounds[0] < manifest.bounds[2] &&
    manifest.bounds[1] < manifest.bounds[3] &&
    Math.abs(manifest.bounds[0]) <= 180 &&
    Math.abs(manifest.bounds[2]) <= 180 &&
    Math.abs(manifest.bounds[1]) <= 90 &&
    Math.abs(manifest.bounds[3]) <= 90

  const centreOk =
    finitePair(manifest.centre) && Math.abs(manifest.centre[0]) <= 180 && Math.abs(manifest.centre[1]) <= 90

  const optionalOk =
    (manifest.labels === undefined || Array.isArray(manifest.labels)) &&
    (manifest.scale === undefined || (Number.isFinite(manifest.scale) && manifest.scale > 0))

  const namesOk = ['tiles', 'surfaces', 'meshes', 'signs', 'places', 'trafficLights', 'countries', 'seaTiles'].every((field) =>
    optionalName(manifest[field]),
  )

  return zoomOk && boundsOk && centreOk && optionalOk && namesOk && worldShapeOk(manifest.world)
}

/** 把清單欄位換算成畫面要用的完整位址。 */
// eslint-disable-next-line @typescript-eslint/no-explicit-any
function toMapData(base: string, manifest: any, folder: string, sea: boolean): MapData {
  const under = (name: string | null | undefined) => (name ? `${base}/${name}` : null)
  return {
    tiles: sea ? seaTilesUrl(folder) : `${folder}/{z}/{x}/{y}.pbf`,
    surfaces: manifest.surfaces ? `${base}/${manifest.surfaces}/{z}/{x}/{y}.pbf` : null,
    raised: manifest.surfaces ? `${base}/${manifest.surfaces}/raised` : null,
    meshes: under(manifest.meshes),
    signs: manifest.signs ? `${base}/${manifest.tiles}/${manifest.signs}` : null,
    minzoom: manifest.minzoom,
    maxzoom: manifest.maxzoom,
    bounds: manifest.bounds,
    world: manifest.world?.file
      ? {
          url: `${base}/${manifest.world.file}`,
          bounds: manifest.world.bounds,
          cut: manifest.world.cut ?? [null, null, null, null],
        }
      : null,
    centre: manifest.centre,
    labels: (manifest.labels ?? []).filter(
      (label: MapLabel) =>
        label && typeof label.name === 'string' && typeof label.kind === 'string' && finitePair(label.at),
    ),
    places: under(manifest.places),
    trafficLights: under(manifest.trafficLights),
    countries: under(manifest.countries),
    scale: manifest.scale ?? ETS2_SCALE,
    builder: Number.isFinite(manifest.source?.builder) ? manifest.source.builder : null,
  }
}

/** 實際抓取並解析一個建置版本的地圖；任何失敗都回 `null`。 */
async function fetchMap(base: string): Promise<MapData | null> {
  try {
    const response = await fetch(`${base}/map.json`, {
      cache: 'no-store',
      signal: AbortSignal.timeout(10_000),
    })
    const manifest = response.ok ? await response.json() : null
    if (!validManifest(manifest)) return null

    // 匯出自帶的磚塊資料夾（每次匯出換新名）；舊版未命名時用 `tiles`。
    const folder = `${base}/${manifest.tiles ?? 'tiles'}`

    // 純外海磚塊只列名單、不實際寫檔，要在地圖索取磚塊前先知道。
    // 名單讀不到也不打緊：退回一般磚塊，缺失的外海磚塊視為空白，
    // 不值得為此整張地圖都畫不出來。
    let sea = false
    if (manifest.seaTiles) {
      try {
        await loadSeaTiles(folder, `${base}/${manifest.seaTiles}`)
        sea = true
      } catch {
        sea = false
      }
    }
    return toMapData(base, manifest, folder, sea)
  } catch {
    return null
  }
}

/** 位址 `base` 的地圖，每個建置版本只載入一次。 */
function load(base: string, built: number | null): Promise<MapData | null> {
  const key = `${base}#${built ?? ''}`
  const cached = loading.get(key)
  if (cached) return cached
  const pending = fetchMap(base)
  loading.set(key, pending)
  // 失敗不永久快取：下次掛載或主機再告知時重試（地圖可能剛建好，
  // 或主機的檔案服務已恢復）。
  void pending.then((data) => {
    if (data === null && loading.get(key) === pending) loading.delete(key)
  })
  return pending
}

/** 目前顯示的地圖：`null` 為沒有，`undefined` 為尚未知道。 */
export function loadMapData(): Promise<MapData | null | undefined> {
  const { base, built } = useMapFolder.getState()
  return base === null || base === undefined ? Promise.resolve(base) : load(base, built)
}

/** 目前顯示的地圖有變（換地圖、換建置版本、主機首次告知）便呼叫 `listener`；
 * 回傳停止監聽的函式。 */
export function onMapChange(listener: () => void): () => void {
  return useMapFolder.subscribe(listener)
}

// 一知道是哪張地圖便先抓，畫面要顯示時已備好。
useMapFolder.subscribe((state) => {
  if (state.base) load(state.base, state.built)
})
void loadMapData()

/** 目前的地圖：`null` 為沒有，`undefined` 為載入中（或主機尚未告知）。
 * 換了地圖（玩另一個檔案）會在載入完成後換上。 */
export function useMapData(): MapData | null | undefined {
  const base = useMapFolder((state) => state.base)
  const built = useMapFolder((state) => state.built)
  const key = `${base}#${built ?? ''}`
  const [loaded, setLoaded] = useState<{
    key: string
    data: MapData | null
  } | null>(null)
  // 載入失敗後主機再告知同一張地圖時遞增，令快取允許的重試真的傳到
  // 這個 hook，不必等重新掛載才不再顯示「沒有地圖」。
  const [attempt, setAttempt] = useState(0)
  useEffect(
    () =>
      onMapChange(() => {
        if (loaded?.key === key && loaded.data === null) setAttempt((count) => count + 1)
      }),
    [loaded, key],
  )
  useEffect(() => {
    if (!base) return
    let current = true
    load(base, built).then((data) => current && setLoaded({ key, data }))
    return () => {
      current = false
    }
  }, [base, built, key, attempt])
  if (base === null || base === undefined) return base
  return loaded?.key === key ? loaded.data : undefined
}

/** 目前地圖城市之間的比例（見 `MapData.scale`；未有地圖時用 ETS2 的），
 * 供距離與時間換算成遊戲 GPS 的單位。 */
export function useMapScale(): number {
  return useMapData()?.scale ?? ETS2_SCALE
}
