/**
 * 開機畫面找品牌標誌時用的品牌對照。
 *
 * 遊戲本體與 DLC 內建的貨車品牌 id（def/vehicle/truck 之下）。
 */
export const GAME_BRANDS = ['daf', 'iveco', 'man', 'mercedes', 'renault', 'scania', 'volvo'] as const

/**
 * 品牌不屬於遊戲內建、甚至沒有標明品牌的改裝車輛：以其品牌 id 對照應顯示的品牌標誌。
 * 例如 Oyuncuyusbis 的 Travego 16 SHD 回報 `t16shd` 與 "Travego 16SHD (OB)"，實為 Mercedes-Benz；
 * 其 Setra 車款則回報 "Setra" 與 "Daimler Setra S531DT"（車主 2026-10-24 提供）。
 */
const MOD_BRAND_ALIASES: Readonly<Record<string, string>> = {
  t16shd: 'mercedes',
  setra516hd: 'setra',
  setradt531: 'setra',
}

/** 把品牌 id 與品牌名稱拆成小寫單字，供比對內建品牌之用。 */
function brandWords(brandId: string, brand: string): string[] {
  return `${brandId} ${brand}`.toLowerCase().split(/[^a-z0-9]+/)
}

/** 去除重複與空字串，同時保留原有先後次序。 */
function distinctIds(ids: readonly string[]): string[] {
  return [...new Set(ids)].filter((id) => id !== '')
}

/**
 * 依序回傳應嘗試尋找標誌的品牌 id：先是車輛自身的 `brandId`（遊戲內建或改裝車輛皆可），
 * 其次是未標明品牌的改裝車輛所屬品牌（`MOD_BRAND_ALIASES`），最後是從品牌 id 或品牌名稱的
 * 單字中認出的遊戲內建品牌——改裝版 DAF XG+ 回報 `new_daf` 與 "DAF"，Mercedes-Benz 車款則
 * 回報 "Mercedes-Benz"，兩者都能由此認出。
 */
export function logoBrands(brandId: string, brand: string): string[] {
  const words = brandWords(brandId, brand)
  const recognised = GAME_BRANDS.filter((gameBrand) => words.includes(gameBrand))
  return distinctIds([brandId, MOD_BRAND_ALIASES[brandId] ?? '', ...recognised])
}
