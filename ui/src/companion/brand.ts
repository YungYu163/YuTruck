// YestPlay 品牌資料（GPL-3.0-or-later，基於 WestPlay 2.4.1 的非官方分支）。

/** companion 各處顯示的 YestPlay 身份：名稱、署名、標誌與版本。 */
export const BRAND = {
  name: 'YestPlay',
  byline: 'by YUX2004',
  logo: '/yestplay.svg',
  /** 建置版本，顯示於左欄黃色卡與「關於」頁；改版時記得同步更新。 */
  version: '2.5.0-yux2004',
  /** 本分支的基礎，凡顯示版本之處一併致謝。 */
  base: 'Based on WestPlay 2.4.1',
} as const
