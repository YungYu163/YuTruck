// 全螢幕播放時側邊欄的探出行為：
// 指標移到畫面左緣中段時探出，停留在欄上或其旁時維持，
// 移開或離開畫面後收回。判斷邏輯與 React 綁定分開，方便單獨驗證。

import { type RefObject, useEffect, useState } from 'react'

/** 頁面上的矩形範圍（頁面像素，欄位與 DOMRect 對應）。 */
export interface Box {
  left: number
  top: number
  width: number
  height: number
}

/** 左緣觸發區的寬度，佔區域寬度的比例。 */
export const EDGE_ZONE = 0.06
/** 觸發區的縱向範圍（高度比例）：取中段，避開播放器角落的按鈕。 */
export const MIDDLE_FROM = 0.3
export const MIDDLE_TO = 0.7
/** 探出後，指標在此距離內（頁面像素）仍視為停留在欄旁。 */
export const STAY_MARGIN = 48

type Pointer = { x: number; y: number } | null

/** 指標是否落在左緣中段的觸發區內。 */
function inTriggerZone(relX: number, relY: number, area: Box): boolean {
  return relX <= area.width * EDGE_ZONE && relY >= MIDDLE_FROM && relY <= MIDDLE_TO
}

/** 已探出時，指標是否仍在欄身或其旁的保留範圍內。 */
function withinStayRange(peeking: boolean, pointerX: number, area: Box, sidebarRight: number): boolean {
  const edge = Math.max(sidebarRight, area.left + area.width * EDGE_ZONE)
  return peeking && pointerX <= edge + STAY_MARGIN
}

/**
 * 側邊欄此刻應否探出：
 * `pointer` 為 null（互動鍵已放開）或落在區域外時收回；
 * 落在左緣中段時探出；其餘情況視乎先前狀態與保留範圍。
 * `sidebarRight` 是探出時側邊欄的右緣位置。
 */
export function sidebarPeeks(
  peeking: boolean,
  pointer: { x: number; y: number } | null,
  area: Box,
  sidebarRight: number,
): boolean {
  if (!pointer) return false
  const relX = pointer.x - area.left
  const relY = (pointer.y - area.top) / area.height
  if (relX < 0 || relY < 0 || relY > 1) return false
  if (inTriggerZone(relX, relY, area)) return true
  return withinStayRange(peeking, pointer.x, area, sidebarRight)
}

/**
 * 全螢幕播放（`watching`）時，依指標位置決定側邊欄是否探出；
 * `area` 為包含 `.sidebar` 的區域。非播放狀態一律回傳 false。
 */
export function useSidebarPeek(watching: boolean, area: RefObject<HTMLElement | null>): boolean {
  const [peeking, setPeeking] = useState(false)

  useEffect(() => {
    if (!watching) return
    let current = false
    const update = (pointer: Pointer) => {
      const element = area.current
      if (!element) return
      const sidebar = element.querySelector('.sidebar')
      const next = sidebarPeeks(
        current,
        pointer,
        element.getBoundingClientRect(),
        sidebar?.getBoundingClientRect().right ?? 0,
      )
      if (next !== current) {
        current = next
        setPeeking(next)
      }
    }
    const onMove = (event: PointerEvent) => update({ x: event.clientX, y: event.clientY })
    const onLeave = () => update(null)
    window.addEventListener('pointermove', onMove)
    document.documentElement.addEventListener('pointerleave', onLeave)
    return () => {
      window.removeEventListener('pointermove', onMove)
      document.documentElement.removeEventListener('pointerleave', onLeave)
      // 播放結束後回到收起狀態，下次播放由收起開始。
      setPeeking(false)
    }
  }, [watching, area])

  return watching && peeking
}
