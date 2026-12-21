import type { HostStatus, MapStatus, ProfileMap } from './useHostStatus'

/**
 * YestPlay 地圖準備「一輪」進度（companion 重寫，第 4 批地圖組）。
 *
 * 一輪＝自準備開始起曾經等待或正在製作的地圖（以 mapKey 識別，
 * 共用同一張地圖的玩家檔案只計一份）。進度條與側欄共用同一
 * 計算：每張地圖等份，完成計全份，製作中按其自身進度，等待
 * 計零——但排隊等共用基礎層的存檔例外（見 shareOf）。
 * 分層加載：原版基礎層佔 MOD 存檔總量的首 40%；原版存檔排在
 * MOD 存檔之後時，基礎層進度即其自身進度除以 0.4（封頂 1），
 * 基礎層完成後原版直接就緒、不重算；反之 MOD 存檔排在原版
 * 之後，進度為基礎層進度乘 0.4。雙存檔進度因此同步顯示，
 * 不會一邊 100% 一邊像卡住。
 */
export type MapRound = string[]

const BASE_LAYER_SHARE = 0.4

/** 尚未完成：製作中、排隊、等遊戲關閉或等記憶體。 */
export function pending(status: MapStatus): boolean {
  switch (status.state) {
    case 'building':
    case 'queued':
    case 'waitingForGame':
    case 'waitingForMemory':
      return true
    default:
      return false
  }
}

/** 地圖識別鍵：遊戲＋資料夾（無資料夾用玩家檔案目錄）＋ProMods 與否。 */
export function mapKey(map: ProfileMap): string {
  return [map.game, map.folder || map.dir, map.promods ? 'promods' : ''].join('|')
}

/** 依主機最新狀態推進一輪：待辦地圖加入；無待辦則一輪結束。 */
export function nextRound(round: MapRound, maps: ProfileMap[]): MapRound {
  const waiting = maps.filter((each) => pending(each.status)).map(mapKey)
  if (waiting.length === 0) return []
  const known = new Set(round)
  const joined = [...round]
  for (const key of waiting) {
    if (!known.has(key)) {
      known.add(key)
      joined.push(key)
    }
  }
  return joined
}

function hasMods(map: ProfileMap): boolean {
  return (map.mapMods ?? []).length > 0
}

/** 單張地圖在本輪已完成的份額（0 至 1）。 */
function shareOf(key: string, maps: ProfileMap[], making: number, buildingMap: ProfileMap | undefined): number {
  const each = maps.find((map) => mapKey(map) === key)
  if (!each) return 1
  const { status } = each
  if (status.state === 'building') return making
  if (status.state === 'queued' && buildingMap && (buildingMap.map ?? each.map) === each.map) {
    // 共用基礎層同步：見檔頭說明。
    if (!hasMods(each) && hasMods(buildingMap)) return Math.min(making / BASE_LAYER_SHARE, 1)
    if (hasMods(each) && !hasMods(buildingMap)) return making * BASE_LAYER_SHARE
  }
  return pending(status) ? 0 : 1
}

/** 本輪總進度 0 至 1；無一輪進行中回 null。 */
export function roundProgress(round: MapRound, maps: ProfileMap[], making: number): number | null {
  if (round.length === 0) return null
  const buildingMap = maps.find((each) => each.status.state === 'building')
  const total = round.reduce((sum, key) => sum + shareOf(key, maps, making, buildingMap), 0)
  return total / round.length
}

/** companion 跟隨中的一輪（跨主機每次狀態更新）。 */
let followed: MapRound = []

function mapsOf(status: HostStatus): ProfileMap[] {
  if (status.profileMaps.length > 0) return status.profileMaps
  // 新玩家尚無玩家檔案清單：以目前遊玩檔案的地圖為準。
  return [{ game: 'ets2', dir: '', folder: '', status: status.map }]
}

/** 主機每次送來狀態時呼叫，推進一輪。 */
export function followRound(status: HostStatus): void {
  followed = nextRound(followed, mapsOf(status))
}

/** 跟隨中的一輪目前進度；無一輪回 null。 */
export function roundShown(status: HostStatus | null, making: number): number | null {
  return status ? roundProgress(followed, mapsOf(status), making) : null
}

/** 製作進度倒退＝重新開始，進度條須跟著重來，不停在舊高位。 */
export function startedOver(last: number | null, done: number | null): boolean {
  return last !== null && done !== null && done < last
}
