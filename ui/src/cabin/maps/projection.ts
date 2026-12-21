// 遊戲地面座標與地圖經緯度之間的換算。
//
// 遊戲地面以米為單位，x 向東、z 向南。把它攤在赤道上對應經緯度：
// 赤道附近一經度與一緯度的地面距離相同，Web Mercator 的變形亦最輕微。
// 此常數必須與地圖資料匯出端所用的每度米數一致，否則整張地圖會錯位。

/** 赤道上一度對應的米數。 */
export const METRES_PER_DEGREE = 111_319.490_793_273_57

/** 遊戲地面座標換成 [經度, 緯度]；向南的 z 對應緯度遞減，故取負。 */
export function toLngLat(x: number, z: number): [number, number] {
  return [x / METRES_PER_DEGREE, -z / METRES_PER_DEGREE]
}

/** [經度, 緯度] 換回遊戲地面座標，是 toLngLat 的逆運算。 */
export function fromLngLat(lng: number, lat: number): [x: number, z: number] {
  return [lng * METRES_PER_DEGREE, -lat * METRES_PER_DEGREE]
}

/** 在指定 MapLibre 縮放級別（512 像素圖磚）下，每米地面佔多少螢幕像素。 */
export function pixelsPerMetre(zoom: number): number {
  const worldPixels = 512 * 2 ** zoom
  const worldMetres = 360 * METRES_PER_DEGREE
  return worldPixels / worldMetres
}

/** 遊戲世界中兩個 [經度, 緯度] 點之間的地面距離，單位為米。 */
export function metresBetween(a: [number, number], b: [number, number]): number {
  const degrees = Math.hypot(a[0] - b[0], a[1] - b[1])
  return degrees * METRES_PER_DEGREE
}

/**
 * 地名標籤的顯示半徑（米）：取畫面寬度所涵蓋地面的一倍半，
 * 讓地名在地點本身進入畫面前稍早出現。
 */
export function labelRange(zoom: number, width: number): number {
  return (width * 1.5) / pixelsPerMetre(zoom)
}
