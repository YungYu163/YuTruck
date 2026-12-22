/**
 * 玩家離開地圖時留下的視角，跨越地圖重建（開發時熱重載、頁面重載、程式重啟）保存：
 * 跟隨車輛時選定的縮放，以及瀏覽地圖期間停留的位置、縮放與轉向。
 * 存在頁面的 local storage；讀不到或存不下時，一律當作沒有保存過、用預設視角。
 */

/** 瀏覽地圖時停留的視角。 */
export interface BrowsedView {
  center: [number, number]
  zoom: number
  bearing: number
  pitch: number
  /** 開始瀏覽那一刻的縮放（liveMap 據此判斷：結束時縮放不同，即玩家親自選的）。 */
  from: number
}

/** 保存下來的整份視角。 */
export interface SavedView {
  /** 跟隨鏡頭比速度自動縮放多放了多少（或少了多少）。 */
  zoomOffset: number
  browse: BrowsedView | null
}

const STORAGE_KEY = 'yestplay.map.view'

type Storage = Pick<globalThis.Storage, 'getItem' | 'setItem'>

/** 頁面的 local storage；取不到（例如被瀏覽器拒絕）回傳 null。 */
function pageStorage(): Storage | null {
  try {
    return window.localStorage
  } catch {
    return null
  }
}

function isObjectLike(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null
}

function isFiniteNumber(value: unknown): value is number {
  return typeof value === 'number' && Number.isFinite(value)
}

/** 驗證存下來的瀏覽視角：形狀或數值有任何不妥，回傳 null（整份視角作廢）。 */
function checkedBrowse(raw: unknown): BrowsedView | null {
  if (!isObjectLike(raw) || !Array.isArray(raw.center) || raw.center.length !== 2) return null
  const [lng, lat] = raw.center
  if (![lng, lat, raw.zoom, raw.bearing, raw.pitch, raw.from].every(isFiniteNumber)) return null
  return {
    center: [lng as number, lat as number],
    zoom: raw.zoom as number,
    bearing: raw.bearing as number,
    pitch: raw.pitch as number,
    from: raw.from as number,
  }
}

/** 上次保存的視角；沒有、或讀出來不像一份視角時回傳 null。 */
export function loadView(from: Storage | null = pageStorage()): SavedView | null {
  try {
    const parsed: unknown = JSON.parse(from?.getItem(STORAGE_KEY) ?? 'null')
    if (!isObjectLike(parsed) || !isFiniteNumber(parsed.zoomOffset)) return null
    if (parsed.browse === null || parsed.browse === undefined) {
      return { zoomOffset: parsed.zoomOffset, browse: null }
    }
    const browse = checkedBrowse(parsed.browse)
    if (!browse) return null
    return { zoomOffset: parsed.zoomOffset, browse }
  } catch {
    return null
  }
}

/** 保存視角（頁面存不下任何東西時，靜靜地甚麼也不做）。 */
export function saveView(view: SavedView, to: Storage | null = pageStorage()) {
  try {
    to?.setItem(STORAGE_KEY, JSON.stringify(view))
  } catch {
    // 儲存空間已滿或被拒絕：這次視角就不保存了。
  }
}
