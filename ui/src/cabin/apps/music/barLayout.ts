/**
 * 音樂頂欄的幾何計算（供 MusicApp.tsx 使用）。
 *
 * 頂欄中間有兩件東西：分頁列與搜尋入口。兩者的位置不交給瀏覽器
 * 自動排版，而是先在這裏算好像素座標，狀態切換時便只是平移加
 * 縮放，動畫自然順滑。
 *
 * 兩種狀態：
 * - 未搜尋：分頁列與搜尋圓鈕並排，整組盡量置中，但不可壓到
 *   左右兩側的按鈕（左邊返回、右邊登入或帳戶）。
 * - 搜尋中：分頁列縮成左邊一個圓鈕（即關閉鈕），搜尋欄佔據
 *   其餘空間，直到右側按鈕之前。
 */

/** 圓鈕直徑，亦即頂欄高度（對應 appleMusic.css 的 --am-bar）；
 *  矮螢幕的頂欄較細，屆時由 BarSizes.circle 傳入實測值。 */
export const CIRCLE = 76
/** 分頁列與搜尋圓鈕／搜尋欄之間的距離。 */
export const INNER = 14
/** 頂欄兩側按鈕與中間組合之間至少要留的空位。 */
export const GAP = 16

export interface BarSizes {
  /** 頂欄全寬。 */
  bar: number
  /** 左側佔用寬度（返回鈕；沒有時為 0）。 */
  start: number
  /** 右側佔用寬度（登入或帳戶；沒有時為 0）。 */
  end: number
  /** 分頁列全部展開時的自身寬度。 */
  tabs: number
  /** 圓鈕直徑；不傳則用 CIRCLE。 */
  circle?: number
}

export interface Place {
  left: number
  width: number
}

/**
 * 過渡期間一件東西的畫法：版面只排一次，排在較大的那個位置
 * （box），再平移（shift）到實際顯示處，並由右邊裁走多出的
 * 部分（cut）。直接改寬高會令玻璃模糊重算、連側欄一起閃爍，
 * 所以用平移加裁切代替。
 */
export function framed(box: Place, shown: Place): { left: number; width: number; shift: number; cut: number } {
  const cut = box.width > shown.width ? box.width - shown.width : 0
  return { left: box.left, width: box.width, shift: shown.left - box.left, cut }
}

/** 按目前狀態算出分頁列與搜尋入口各自的位置與寬度。 */
export function barLayout(sizes: BarSizes, searching: boolean): { tabs: Place; search: Place } {
  const circle = sizes.circle ?? CIRCLE
  // 中間組合可用的左右邊界：兩側有按鈕時要再退開 GAP。
  const leftEdge = sizes.start > 0 ? sizes.start + GAP : 0
  const rightEdge = sizes.bar - (sizes.end > 0 ? sizes.end + GAP : 0)

  if (searching) {
    const fieldLeft = leftEdge + circle + INNER
    return {
      tabs: { left: leftEdge, width: circle },
      // 欄位至少保持一個圓鈕寬，空間再窄也不會縮成一條線。
      search: { left: fieldLeft, width: Math.max(circle, rightEdge - fieldLeft) },
    }
  }

  const groupWidth = sizes.tabs + INNER + circle
  const centredLeft = (sizes.bar - groupWidth) / 2
  // 先求置中；若會壓到右邊便向左退；若連左邊也守不住，
  // 寧可貼著左邊界（守左不守右），不遮返回鈕。
  const left = Math.max(leftEdge, Math.min(centredLeft, rightEdge - groupWidth))
  return {
    tabs: { left, width: sizes.tabs },
    search: { left: left + sizes.tabs + INNER, width: circle },
  }
}
