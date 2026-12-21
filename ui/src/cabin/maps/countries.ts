// 地圖每個格子屬於哪個國家，以及各國的時區。資料來自地圖匯出時
// 一併寫出的 countries.json（與圖磚放在一起），供駕駛室時鐘換算
// 當地時間使用。

/**
 * 中歐時區（分鐘）：ETS2 的 SDK 遊戲時間所屬時區。舊地圖匯出時
 * 未有寫明所屬遊戲的基準時區，便以此為準。
 */
const CENTRAL_EUROPE_MINUTES = 120

/** 地圖的國家格網（countries.json 讀入後的形態）連同各國時區。 */
export interface CountryGrid {
  cell: number
  x: number
  z: number
  width: number
  height: number
  /** 每格的國家編號，由西北角起逐行排列；0 表示附近沒有國家。 */
  cells: Uint8Array
  /** 各國的時區（分鐘），以國家編號為鍵。 */
  zones: Map<number, number>
  /** 國內時區與全國不同的地區（例如 ATS 的納瓦霍保留地、埃爾帕索）。 */
  areas: ZoneArea[]
  /** SDK 遊戲時間所屬時區（分鐘）：ETS2 為 120，ATS 為 -360。 */
  base: number
}

/** 國內一處時區不同的地區：其矩形範圍（東西兩邊的 x、南北兩邊的 z，米）。 */
export interface ZoneArea {
  country: number
  x: [number, number]
  z: [number, number]
  zone: number
}

/** 判斷未知資料是否為有限數字的配對（地區矩形的一邊）。 */
function isFinitePair(value: unknown): value is [number, number] {
  return Array.isArray(value) && value.length === 2 && value.every(Number.isFinite)
}

/** 判斷未知資料是否為完整的時區地區記錄；不完整的直接棄用。 */
function isZoneArea(value: unknown): value is ZoneArea {
  const candidate = (value ?? {}) as Partial<ZoneArea>
  return (
    Number.isFinite(candidate.country) &&
    isFinitePair(candidate.x) &&
    isFinitePair(candidate.z) &&
    Number.isFinite(candidate.zone)
  )
}

/**
 * 讀入地圖匯出的格網資料；格式不符（缺欄位或格子數目對不上）時回傳 null。
 * 格子以十六進位字串儲存，每格兩位數字；讀不懂的格子當作 0。
 * 舊地圖沒有時區地區與基準時區欄位，分別以空清單與中歐時區代替。
 */
export function parseGrid(json: unknown): CountryGrid | null {
  const raw = (json ?? {}) as Record<string, unknown>
  const { cell, x, z, width, height, cells, zones, areas, base } = raw
  if (
    typeof cell !== 'number' ||
    typeof x !== 'number' ||
    typeof z !== 'number' ||
    typeof width !== 'number' ||
    typeof height !== 'number' ||
    typeof cells !== 'string' ||
    cells.length !== width * height * 2
  ) {
    return null
  }

  const decoded = new Uint8Array(width * height)
  for (let i = 0; i < decoded.length; i++) {
    decoded[i] = parseInt(cells.slice(i * 2, i * 2 + 2), 16) || 0
  }
  const zoneEntries = Object.entries((zones ?? {}) as Record<string, unknown>)
  return {
    cell,
    x,
    z,
    width,
    height,
    cells: decoded,
    zones: new Map(zoneEntries.map(([id, minutes]) => [Number(id), Number(minutes)])),
    areas: Array.isArray(areas) ? areas.filter(isZoneArea) : [],
    base: typeof base === 'number' ? base : CENTRAL_EUROPE_MINUTES,
  }
}

/**
 * 座標 x、z（米）所屬的國家編號，即該格記錄的國家（匯出時，沒有
 * 國家道路經過的格子會填上最接近的國家）。格網之外或附近沒有
 * 國家時回傳 0。
 */
export function countryAt(grid: CountryGrid, x: number, z: number): number {
  const column = Math.floor((x - grid.x) / grid.cell)
  const row = Math.floor((z - grid.z) / grid.cell)
  const inside = column >= 0 && row >= 0 && column < grid.width && row < grid.height
  return inside ? grid.cells[row * grid.width + column] : 0
}

/**
 * 座標 x、z 的時區（分鐘）：若該處屬於國內時區不同的地區，用該地區的；
 * 否則用所屬國家的。兩者都無從得知時回傳 undefined。
 */
export function zoneAt(grid: CountryGrid, x: number, z: number): number | undefined {
  const country = countryAt(grid, x, z)
  const special = grid.areas.find(
    (area) => area.country === country && x >= area.x[0] && x <= area.x[1] && z >= area.z[0] && z <= area.z[1],
  )
  return special ? special.zone : grid.zones.get(country)
}

/**
 * 座標 x、z 的時鐘與遊戲時間相差多少分鐘。國家或其時區不明時，
 * 不作調整，回傳 0。
 */
export function clockShiftAt(grid: CountryGrid, x: number, z: number): number {
  const zone = zoneAt(grid, x, z)
  return zone === undefined ? 0 : zone - grid.base
}
