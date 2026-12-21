import { useEffect, useReducer } from 'react'
import { GuidanceCard } from '../maps/GuidanceCard'
import { useCabin } from '../state/store'
import { useMapGrown } from './idle'
import { MapView } from './MapView'
import { useAnyWidget } from './widgetState'
import { DestinationWidget, NowPlayingWidget } from './widgets'
import './dashboard.css'

/*
 * YestPlay 儀表板：地圖佔據主要畫面，右側直欄依序放轉向提示、正在播放與目的地三張卡。
 * 駕駛中長時間無人操作且設定允許時（idle.ts 判定），右欄滑出畫面、地圖擴至全寬；
 * 任何操作或減速都會令右欄回來。擴縮全程只用 transform（dashboard.css），
 * 地圖本身只在擴展前以全寬重繪一次，避免逐幀改寬度拖慢幀率。
 */

/** 地圖擴縮動畫時長，必須與 shell.css 的 --motion-duration 一致。 */
const MOTION_MS = 650
/** 縮回完成後多等一拍才收起全寬內容，確保動畫真正結束。 */
const SETTLE_MS = 100

/**
 * 地圖擴展的四個階段：
 * - rest：靜止，右欄在場，地圖內容只繪可見寬度；
 * - wide：內容已先擴至全寬並上屏，尚未開始移動；
 * - grown：已擴至全寬，右欄滑出；
 * - shrinking：縮回中，內容仍保持全寬直至動畫結束。
 */
type Growth = 'rest' | 'wide' | 'grown' | 'shrinking'

type GrowthEvent = { type: 'want'; grown: boolean } | { type: 'arrived' } | { type: 'settled' }

/** 階段轉移表：中途反悔（擴到一半要縮、縮到一半要擴）直接跳到對應階段，不重播前置步驟。 */
function growthReducer(now: Growth, event: GrowthEvent): Growth {
  switch (event.type) {
    case 'want':
      if (event.grown) return now === 'rest' ? 'wide' : now === 'shrinking' ? 'grown' : now
      return now === 'grown' ? 'shrinking' : now === 'wide' ? 'rest' : now
    case 'arrived':
      return now === 'wide' ? 'grown' : now
    case 'settled':
      return now === 'shrinking' ? 'rest' : now
  }
}

function useGrowth(grown: boolean): Growth {
  const [growth, dispatch] = useReducer(growthReducer, 'rest')

  useEffect(() => {
    dispatch({ type: 'want', grown })
  }, [grown])

  useEffect(() => {
    if (growth === 'wide') {
      // 等兩幀：第一幀排版全寬內容，第二幀確保地圖已按全寬繪好並顯示，移動才開始。
      let second = 0
      const first = requestAnimationFrame(() => {
        second = requestAnimationFrame(() => dispatch({ type: 'arrived' }))
      })
      return () => {
        cancelAnimationFrame(first)
        cancelAnimationFrame(second)
      }
    }
    if (growth === 'shrinking') {
      const timer = setTimeout(() => dispatch({ type: 'settled' }), MOTION_MS + SETTLE_MS)
      return () => clearTimeout(timer)
    }
  }, [growth])

  return growth
}

/** 依右欄有無與擴展階段組裝根節點 class，名稱與 dashboard.css 的選擇器一一對應。 */
function dashboardClasses(anyWidget: boolean, growth: Growth): string {
  const classes = ['screen', 'dashboard']
  if (anyWidget) classes.push('has-widgets')
  if (growth !== 'rest') classes.push('map-wide')
  if (growth === 'grown') classes.push('map-grown')
  if (growth === 'grown' || growth === 'shrinking') classes.push('map-moving')
  return classes.join(' ')
}

export function Dashboard() {
  // 右欄三張卡全無內容（設定關閉且無路線）時，地圖直接佔滿全寬。
  const anyWidget = useAnyWidget()
  const growEnabled = useCabin((state) => state.mapGrows)
  const grown = useMapGrown(growEnabled && anyWidget)
  const growth = useGrowth(grown)

  return (
    <section className={dashboardClasses(anyWidget, growth)} aria-label="Dashboard">
      <MapView />
      <div className="widgets" hidden={!anyWidget}>
        <GuidanceCard variant="widget" />
        <NowPlayingWidget />
        <DestinationWidget />
      </div>
    </section>
  )
}
