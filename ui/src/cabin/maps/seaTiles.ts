import type maplibregl from 'maplibre-gl'

/**
 * 純海面圖磚的處理：地圖建置時不逐塊寫出海面圖磚，只列一份清單
 * （地圖資料 crates/mapdata 的 tiles.rs `SeaTiles`）。道路相距很遠的地圖，
 * 中間大片是海，逐塊寫會是數十萬塊內容相同的細小檔案。
 *
 * 地圖圖磚經自家協定取得：清單上有列的，交回該縮放級別共用的一塊海面圖磚
 * （內容與逐塊寫出的完全相同，只存一份）；其餘照常抓取。
 * 抓不到的圖磚當作該處無內容，與 MapLibre 對缺失圖磚的處理一致。
 * 協定由建立地圖的一方註冊（addSeaProtocol），令讀地圖資料時不必載入 MapLibre。
 */

const SCHEME = 'westplay-sea'
const SCHEME_PREFIX = `${SCHEME}://`

/** 一幅地圖的海面清單（建置時寫出）：按縮放級別，列出共用海面圖磚的檔案，
 * 以及每列的連續區段（列、起始欄、結束欄）。 */
export interface SeaIndex {
  zooms: Record<string, { tile: string; rows: [number, number, number][] }>
}

/** 清單在記憶體中的形狀，便於逐塊查詢。 */
interface SeaRegistryEntry {
  /** 按縮放級別、再按列：每段的起訖欄首尾相接排成一串。 */
  spansByZoom: Map<number, Map<number, number[]>>
  /** 按縮放級別：共用海面圖磚的地址。 */
  tileAddressByZoom: Map<number, string>
  /** 按縮放級別：已抓取（或抓取中）的海面圖磚內容。 */
  tileBytesByZoom: Map<number, Promise<ArrayBuffer>>
}

/** 各地圖的清單，以其圖磚資料夾地址為鍵。 */
const registry = new Map<string, SeaRegistryEntry>()

/** 交給 MapLibre 的圖磚地址範本，經本協定取得 folder 內的圖磚。 */
export function seaTilesUrl(folder: string): string {
  return `${SCHEME_PREFIX}${folder}/{z}/{x}/{y}.pbf`
}

/** 收下 folder 內圖磚的海面清單，整理成可逐塊查詢的形狀。 */
export function addSeaTiles(folder: string, index: SeaIndex): void {
  const spansByZoom = new Map<number, Map<number, number[]>>()
  const tileAddressByZoom = new Map<number, string>()
  for (const [zoom, { tile, rows }] of Object.entries(index.zooms)) {
    const z = Number(zoom)
    const spansByRow = new Map<number, number[]>()
    for (const [y, first, last] of rows) {
      const spans = spansByRow.get(y) ?? []
      spans.push(first, last)
      spansByRow.set(y, spans)
    }
    spansByZoom.set(z, spansByRow)
    tileAddressByZoom.set(z, `${folder}/${tile}`)
  }
  registry.set(folder, { spansByZoom, tileAddressByZoom, tileBytesByZoom: new Map() })
}

/** 抓取 address 處的清單並收下，作為 folder 內圖磚的海面清單。 */
export async function loadSeaTiles(folder: string, address: string): Promise<void> {
  const response = await fetch(address, { cache: 'no-store', signal: AbortSignal.timeout(10_000) })
  if (!response.ok) throw new Error(`${response.status} ${address}`)
  addSeaTiles(folder, (await response.json()) as SeaIndex)
}

/** 某縮放級別下 (x, y) 這塊圖磚是否列在清單的海面區段內。 */
function isListedSea(entry: SeaRegistryEntry, z: number, x: number, y: number): boolean {
  const spans = entry.spansByZoom.get(z)?.get(y)
  if (!spans) return false
  for (let at = 0; at < spans.length; at += 2) {
    if (spans[at] <= x && x <= spans[at + 1]) return true
  }
  return false
}

/** 拆出本協定地址中的資料夾與圖磚座標；形狀不合回傳 null。 */
function parseTileAddress(url: string): { folder: string; z: number; x: number; y: number; address: string } | null {
  const address = url.startsWith(SCHEME_PREFIX) ? url.slice(SCHEME_PREFIX.length) : url
  const match = /^(.*)\/(\d+)\/(\d+)\/(\d+)\.pbf$/.exec(address)
  if (!match) return null
  return {
    folder: match[1],
    z: Number(match[2]),
    x: Number(match[3]),
    y: Number(match[4]),
    address,
  }
}

/** 取得某縮放級別共用海面圖磚的內容：只抓一次，之後重用；
 * 抓取失敗則清掉紀錄，下次再試。回傳的是副本——交給 MapLibre 的內容
 * 會被送往其 worker，原件在這邊就此消失，不能直接交出。 */
async function sharedSeaBytes(entry: SeaRegistryEntry, z: number, tile: string): Promise<ArrayBuffer> {
  let pending = entry.tileBytesByZoom.get(z)
  if (!pending) {
    pending = fetch(tile).then((response) => {
      if (!response.ok) throw new Error(`${response.status} ${tile}`)
      return response.arrayBuffer()
    })
    pending.catch(() => entry.tileBytesByZoom.delete(z))
    entry.tileBytesByZoom.set(z, pending)
  }
  return (await pending).slice(0)
}

/** MapLibre 向本協定索取 url 這塊圖磚時應交回的內容。 */
export async function seaTile(url: string, signal?: AbortSignal): Promise<ArrayBuffer> {
  const parsed = parseTileAddress(url)
  const address = parsed?.address ?? (url.startsWith(SCHEME_PREFIX) ? url.slice(SCHEME_PREFIX.length) : url)
  const entry = parsed ? registry.get(parsed.folder) : undefined
  if (parsed && entry) {
    const tile = entry.tileAddressByZoom.get(parsed.z)
    if (tile && isListedSea(entry, parsed.z, parsed.x, parsed.y)) {
      return sharedSeaBytes(entry, parsed.z, tile)
    }
  }
  const response = await fetch(address, { signal })
  if (response.ok) return response.arrayBuffer()
  if (response.status === 404) return new ArrayBuffer(0)
  throw new Error(`${response.status} ${address}`)
}

let protocolRegistered = false

/** 讓 MapLibre（library）能經本協定抓圖磚：只註冊一次，在第一幅地圖索取圖磚之前。 */
export function addSeaProtocol(library: typeof maplibregl): void {
  if (protocolRegistered) return
  protocolRegistered = true
  library.addProtocol(SCHEME, async (params, abort) => ({ data: await seaTile(params.url, abort.signal) }))
}
