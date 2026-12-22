// YestPlay 品牌資料（YUX2004 製作）。

/** companion 各處顯示的 YestPlay 身份：名稱、署名、標誌與版本。 */
export const BRAND = {
  name: 'YestPlay',
  byline: 'by YUX2004',
  logo: '/yestplay.svg',
  /** 建置版本，顯示於左欄黃色卡與「關於」頁；改版時記得同步更新。 */
  version: '2.6.0-yux2004',
  /** 署名行，與版本並列顯示（如「YestPlay · 2.6.0-yux2004」）；作者已在版本後綴，不再重複。 */
  base: 'YestPlay',
} as const
