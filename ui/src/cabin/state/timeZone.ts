import { type CountryGrid, clockShiftAt, parseGrid } from '../maps/countries'
import { loadMapData, onMapChange } from '../maps/mapData'
import { useLive } from './store'

// 貨車所在地的時鐘：玩家檔案開了遊戲時區選項（`g_time_zones`）時，
// 時鐘顯示貨車所在國家的時間；關閉時就是遊戲本身的時間，如原廠畫面。
// 遙測的遊戲時間以遊戲自身時區計（ETS2 是中歐、ATS 是 -360，地圖匯出
// 寫在 countries.json 的 `base`）；地圖匯出亦標明每個方格屬於哪國、
// 各國時區多少。駕駛室時鐘的偏移 = 所在國時區減遊戲時區，存進 store
// 的 `clockShift`，所有顯示的時鐘都加上它（shared/host.ts `cabClock`）。

/** 每份國家格網（按檔案地址）只載入一次。 */
const grids = new Map<string, Promise<CountryGrid | null>>()

function loadGrid(url: string): Promise<CountryGrid | null> {
  let grid = grids.get(url)
  if (!grid) {
    grid = fetch(url, { signal: AbortSignal.timeout(15_000) })
      .then((response) => (response.ok ? response.json() : null))
      .then(parseGrid)
      .catch(() => null)
    // 載入失敗不留底：下次同一地圖再來時重新試。
    void grid.then((data) => {
      if (data === null && grids.get(url) === grid) grids.delete(url)
    })
    grids.set(url, grid)
  }
  return grid
}

/**
 * 由現在起讓駕駛室時鐘跟著貨車所在國走。回傳停止函數。
 * 主機告知地圖、檔案選項與貨車位置的次序不定，所以任何一項變了
 * 都重新計偏移。
 */
export function followTimeZone(): () => void {
  // 目前地圖的格網（`null`：未有，或地圖沒有格網）與它來自哪個檔案。
  let grid: CountryGrid | null = null
  let gridFrom: string | null | undefined
  let gridLoading = false

  const apply = () => {
    const { timeZones, telemetry, clockShift } = useLive.getState()
    const shift = timeZones && grid && telemetry ? clockShiftAt(grid, telemetry.x, telemetry.z) : 0
    // 只在變了才寫入：寫入本身會再觸發這裏。
    if (shift !== clockShift) useLive.setState({ clockShift: shift })
  }

  const followMap = async () => {
    const map = await loadMapData()
    const from = map?.countries ?? null
    // 同一地圖再來、而上次格網載入失敗的，要重試；只有格網已在手
    // （或根本沒有格網要載、或正在載）時，主機的重覆告知才是空操作。
    if (from === gridFrom && (from === null || grid !== null || gridLoading)) return
    gridFrom = from
    gridLoading = true
    const loaded = from ? await loadGrid(from) : null
    gridLoading = false
    // 期間換了地圖：由那次載入自己設定。
    if (gridFrom !== from) return
    grid = loaded
    apply()
  }

  const stopLive = useLive.subscribe(apply)
  const stopMap = onMapChange(() => void followMap())
  void followMap()
  return () => {
    stopLive()
    stopMap()
    useLive.setState({ clockShift: 0 })
  }
}
