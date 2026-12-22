// 游標可顯示範圍的計算。
//
// 遊戲會把畫面最外圈像素延伸到螢幕邊框，游標若貼到最邊緣便會照亮
// 那圈邊距，因此游標範圍一律向內收一點；圓角半徑亦同步縮減。

/** 游標與畫面邊緣之間保留的距離（頁面像素）。 */
export const CURSOR_INSET = 2

/** 帶圓角的矩形範圍，單位為頁面像素。 */
export interface RoundedArea {
  left: number
  top: number
  right: number
  bottom: number
  radius: number
}

interface FrameSize {
  width: number
  height: number
}

/** 交給車輛螢幕時採用的整個畫面範圍（方角，之後再統一內縮）。 */
function wholeFrame(frame: FrameSize): RoundedArea {
  return { left: 0, top: 0, right: frame.width, bottom: frame.height, radius: 0 }
}

/** 把範圍夾進畫面內縮後的邊界，圓角隨內縮量減少但不低於零。 */
function insetWithin(edge: RoundedArea, frame: FrameSize): RoundedArea {
  return {
    left: Math.max(edge.left, CURSOR_INSET),
    top: Math.max(edge.top, CURSOR_INSET),
    right: Math.min(edge.right, frame.width - CURSOR_INSET),
    bottom: Math.min(edge.bottom, frame.height - CURSOR_INSET),
    radius: Math.max(0, edge.radius - CURSOR_INSET),
  }
}

/**
 * 游標可出現的範圍：
 * 一般情況下以黑色圓角區域 `corners` 為準；畫面已交給車輛螢幕
 * （`handedOver`）時改用整個畫面。兩者最後都向內收 `CURSOR_INSET`。
 */
export function cursorArea(
  corners: RoundedArea,
  frame: { width: number; height: number },
  handedOver: boolean,
): RoundedArea {
  return insetWithin(handedOver ? wholeFrame(frame) : corners, frame)
}
