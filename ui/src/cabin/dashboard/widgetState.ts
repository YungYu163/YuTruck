import { useShallow } from 'zustand/react/shallow'
import { guidanceOf } from '../maps/guidance'
import { useMapData } from '../maps/mapData'
import { useClockStyle } from '../state/hooks'
import { useCabin, useLive } from '../state/store'
import { useText } from '../state/text'
import { destinationView } from './destination'

/*
 * 儀表板右欄的顯示判定：目的地卡的內容、轉向提示是否出現、整欄有沒有東西可顯示。
 * widgets.tsx 與 Dashboard.tsx 共用這裏的結論，確保「欄位開合」與「卡片內容」永遠一致。
 */

/**
 * 無目的地時的空視圖。刻意用單一常數物件：zustand 淺比較見到同一引用，
 * 便知道「依然無目的地」，不會因每次新建空物件而觸發無謂重繪。
 */
export const EMPTY = { kicker: '', title: '', subtitle: null, detail: '', late: false }

/** 目的地卡的視圖（取貨／送貨／路線終點，見 destination.ts）；無目的地時回傳 EMPTY。 */
export function useDestinationView() {
  const text = useText()
  const labels = useMapData()?.labels
  const clock = useClockStyle()
  return useLive(
    useShallow((state) => {
      const routeEnd = state.route?.nodes.at(-1)?.position ?? null
      const view = destinationView(
        state.job,
        routeEnd,
        state.telemetry,
        labels ?? [],
        text,
        state.clockShift,
        clock,
        state.mph,
      )
      return view ?? EMPTY
    }),
  )
}

/** 轉向提示是否顯示：路線存在且下一步有指示可報（與 GuidanceCard 的判定相同）。 */
export function useGuided(): boolean {
  return useLive((state) => {
    const { route, routeNext, telemetry } = state
    if (route === null) return false
    const step = guidanceOf(
      route.distances,
      route.maneuvers,
      routeNext,
      telemetry?.navigationDistance ?? 0,
    )
    return step !== null
  })
}

/**
 * 右欄是否有任何一張卡要顯示：
 * 轉向提示有指示、正在播放已在設定開啟（它永遠有內容，至少顯示「未播放」）、
 * 或目的地卡已開啟且確有目的地。三者皆無時地圖佔滿全寬。
 */
export function useAnyWidget(): boolean {
  const enabled = useCabin((state) => state.dashboardWidgets)
  const guided = useGuided()
  const hasDestination = useDestinationView() !== EMPTY
  return Boolean(guided || enabled.nowPlaying || (enabled.destination && hasDestination))
}
