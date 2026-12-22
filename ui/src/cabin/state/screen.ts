import type { TruckInfo } from '../../shared/host'
import type { OemStripId } from './oem'

// 駕駛室畫面的種類與每種畫面的適配設定。
// 佈局即遊戲 GPS 被修補的那些，次序跟 crates/shared/screen_layouts.txt
// 一致（次序決定每種佈局的畫面紋理大小，有測試把關）；插件會報告遊戲
// 正在畫哪一種。

export const SCREEN_LAYOUT_IDS = [
  'generic',
  'daf-2021',
  'scania-2025',
  'renault-t-2024',
  'iveco-sway',
  'scania-2025-advanced',
  'volvo-fh',
  'tablet',
  'ob-gps',
  'scania-touring',
  'man-lions-24',
] as const

export type ScreenLayoutId = (typeof SCREEN_LAYOUT_IDS)[number]

export function isScreenLayoutId(value: unknown): value is ScreenLayoutId {
  return SCREEN_LAYOUT_IDS.includes(value as ScreenLayoutId)
}

/** 應用畫格大小：所有佈局的設計畫布。 */
export const SCREEN_WIDTH = 1280
export const SCREEN_HEIGHT = 720

/**
 * 頁面在這種佈局畫面上排版的高度（闊度為 SCREEN_WIDTH）：取顯示部分
 * 的形狀，讓介面貼合而不是被拉伸（crates/shared `page_height`，主機
 * 按它排版，有測試保持兩邊一致）。頁面被壓進畫格的 SCREEN_HEIGHT 行，
 * 遊戲再把它拉回來。未列出的佈局用畫格高度本身。
 */
const PAGE_HEIGHTS: Partial<Record<ScreenLayoutId, number>> = {
  generic: 793,
  'scania-2025': 784,
  'scania-2025-advanced': 711,
  'iveco-sway': 717,
  'volvo-fh': 731,
  tablet: 898,
  // 尚未逐部認識的巴士：先用 Oyuncuyusbis 平板的（每部巴士的玻璃各異，
  // 主機按其形狀排版）。
  'ob-gps': 744,
  'scania-touring': 730,
  'man-lions-24': 784,
}

export function pageHeight(layout: ScreenLayoutId | null): number {
  const height = layout ? PAGE_HEIGHTS[layout] : undefined
  return height ?? SCREEN_HEIGHT
}

/**
 * 畫格像素（SCREEN_WIDTH x SCREEN_HEIGHT，畫面腳本與貨車邊條的量度）
 * 換成這種佈局上的頁面像素，只計直向；橫向兩者相同。
 */
export function pageRows(rows: number, layout: ScreenLayoutId | null): number {
  return (rows * pageHeight(layout)) / SCREEN_HEIGHT
}

/** 車機怎樣貼合某一部貨車的畫面。 */
export interface ScreenProfile {
  /** 開發提示用的名稱，例如 "Scania Smart Dash"。 */
  name: string
  /** 留在車機四周的貨車原廠邊條（玻璃風格），沒有就 `null`。 */
  oemStrip: OemStripId | null
  /**
   * 車機介面的縮放。實體較大的畫面用小於 1，令圖標與文字保持相近的
   * 真實大小、同時放得下更多（主畫面格子會多一欄）。
   */
  scale: number
  /** 側欄應用圖標比其他畫面大多少倍（不設即 1）。 */
  sidebarIcons?: number
  /**
   * 側欄按鈕（主畫面、儀表板、貨車）連同符號的大小，相對其最初尺寸
   * （不設即 `SIDEBAR_BUTTONS`）；不論多大，離側欄底部的距離不變。
   */
  sidebarButtons?: number
  /** 側欄放得下幾個應用格（不設即三個，最多四個）：高畫面放得下第四個，矮的更少。 */
  recents?: number
  /**
   * 矮側欄的間距（頁面單位），比其他畫面緊，令應用留在中間、避開時鐘
   * 與按鈕：應用之間（shell.css: 18）、主畫面符號離底部（58.67）、
   * 貨車與主畫面按鈕符號之間（36）。
   */
  sidebarGaps?: { apps?: number; homeBottom?: number; buttons?: number }
  /**
   * 畫面交回貨車時，車機按鈕坐在哪裏（中心，畫格像素）；只在預設位置
   * （車機範圍左上角）會遮住原廠畫面時才需要指定。
   */
  returnButton?: { x: number; y: number }
  /**
   * 畫面比影像大，遊戲以重覆影像最外圈像素填滿餘下的一圈邊：把那圈
   * 保持這個顏色（CSS 顏色），免得角落的游標把邊點亮。
   */
  rim?: string
  /** 車機、側欄與各畫面四周的邊距（畫格像素；shell.css 的 `--edge`，不設即 16）。 */
  edge?: number
}

/** 車機按鈕的大小；它離車機範圍角落的邊距見下。 */
export const RETURN_BUTTON_SIZE = 72
const RETURN_BUTTON_MARGIN = 32

/**
 * 畫面交回貨車時，車機按鈕的中心（這種佈局上的頁面像素）。
 * `areaLeft` 是車機範圍的左邊起點。
 */
export function returnButtonCentre(
  profile: ScreenProfile,
  areaLeft: number,
  layout: ScreenLayoutId | null,
): { x: number; y: number } {
  const spot = profile.returnButton
  if (spot) return { x: spot.x, y: pageRows(spot.y, layout) }
  const inset = RETURN_BUTTON_MARGIN + RETURN_BUTTON_SIZE / 2
  return { x: areaLeft + inset, y: inset }
}

export interface ProfileEntry {
  layout: ScreenLayoutId
  /** 只適用於這些貨車型號（SDK 型號 id，不連 `vehicle.` 前綴，例如 `scania.s_2016`）。 */
  models?: readonly string[]
  profile: ScreenProfile
}

/** Scania Smart Dash（10.1 吋，23.4 x 14.3 cm）：在駕駛室裏調校過。 */
const SMART_DASH: ScreenProfile = {
  name: 'Scania Smart Dash',
  oemStrip: 'scania-2025',
  // 比 DAF 的顯示大：全部略為縮小，主畫面格子因此多一欄。
  scale: 0.9,
  // 原廠地圖在邊條右邊有一列圓按鈕（上方選單與搜尋、下方回中；
  // ui/dashboard/scania_2025_gps.sii，1440 中 x 137-197）：車機按鈕
  // 放在它們之間的空位，像儀表板自己的一顆。
  returnButton: { x: 148, y: 308 },
  // 畫面超出影像的那圈邊，用儀表板邊條下方的顏色
  // （scania_2025_gps.sii: FF130F0D，alpha-blue-green-red，白底上）。
  rim: '#0d0f13',
}

/**
 * 逐部貨車在駕駛室調校過的畫面。帶 `models` 的條目只適用於那些貨車，
 * 並勝過只按佈局的條目（同一佈局可坐在幾部貨車上，畫面大小各異）。
 */
const PROFILES: readonly ProfileEntry[] = [
  // 側欄在 DAF 邊條上方結束，短得只放三個應用與兩個按鈕：應用之間、
  // 按鈕之間、主畫面鍵離底部都收緊（幾款之中目測選定），令應用留在
  // 中間、貨車鍵貼近主畫面鍵、主畫面鍵避開圓角末端。
  {
    layout: 'daf-2021',
    profile: {
      name: 'DAF 2021',
      oemStrip: 'daf-2021',
      scale: 1,
      sidebarGaps: { apps: 10, homeBottom: 40, buttons: 18 },
    },
  },
  {
    layout: 'generic',
    models: ['scania.s_2016', 'scania.r_2016'],
    profile: {
      name: 'Scania 7"',
      oemStrip: null,
      // 小畫面（約 15 cm 闊），在遊戲裏只佔 254 x 157 像素：全部放大约
      // 1.7 倍，文字真實大小才跟 DAF 畫面相近（主畫面欄數因此較少）。
      // 側欄三個應用，如其他畫面；邊距與面板間距比其他畫面的 16 小，
      // 騰出空間。
      scale: 1.7,
      edge: 10,
    },
  },
  { layout: 'scania-2025', profile: SMART_DASH },
  {
    layout: 'scania-2025-advanced',
    profile: {
      ...SMART_DASH,
      name: 'Scania Smart Dash Advanced',
      // 同一畫面腳本坐在更大的顯示上（12.9 吋，31.5 x 17.5 cm：闊 1.35
      // 倍、高 1.22 倍）。按對角線比例由 10.1 吋的 0.9 換算是 0.7，
      // 真實大小相同；但那樣地圖小字太細看不清，所以比 10.1 吋略大。
      scale: 0.78,
      // 側欄在介面單位裏更高：四格全放得下。
      recents: 4,
    },
  },
  // Volvo FH 2021 與 2024：全畫面，先用 DAF 的尺寸，待在駕駛室調校。
  { layout: 'volvo-fh', profile: { name: 'Volvo FH', oemStrip: null, scale: 1 } },
  // 車機平板，任何貨車可用：iPad Air 的玻璃，23.2 x 16.3 cm，頁面按其
  // 1.425:1 排版，用 DAF 的尺寸，玻璃完整顯示畫格。側欄圖標大四分之
  // 一、主畫面鍵兩倍大，是看圖選定的（原本小得手指按不到）。
  {
    layout: 'tablet',
    profile: { name: 'YestPlay tablet', oemStrip: null, scale: 1, sidebarIcons: 1.25, sidebarButtons: 2 },
  },
  // Oyuncuyusbis 的巴士（mod），各坐在其 GPS 部件上：Setra S 516 HD/2
  // 與 Travego 的平板（20.1 x 12.2 cm）、Setra S 531 DT 的 GPS
  // （17.6 x 10.8 cm）、MAN Lion's Coach 的遊戲便攜導航（13.1 x 7.3 cm）。
  // 主機按每部車玻璃的形狀排版；先用 DAF 的尺寸，待在駕駛室調校。
  { layout: 'ob-gps', models: ['setra516hd'], profile: { name: 'Setra S 516 HD/2', oemStrip: null, scale: 1 } },
  {
    layout: 'ob-gps',
    models: ['t16shd'],
    profile: { name: 'Mercedes-Benz Travego 16 SHD', oemStrip: null, scale: 1 },
  },
  { layout: 'ob-gps', models: ['setradt531'], profile: { name: 'Setra S 531 DT', oemStrip: null, scale: 1 } },
  { layout: 'ob-gps', models: ['manlions'], profile: { name: "MAN Lion's Coach", oemStrip: null, scale: 1 } },
  // Coaches DLC 的巴士（真車有 CarPlay），各用自己的畫面，頁面按顯示
  // 形狀排版。Scania Touring 19.4 x 11.1 cm，用同尺寸 Volvo FH 的 DAF 尺寸。
  { layout: 'scania-touring', profile: { name: 'Scania Touring', oemStrip: null, scale: 1 } },
  // MAN Lion's Coach 15.7 x 9.6 cm：DAF 的 1 倍全部太小，真實大小 1.43
  // 又太大。1.2 是在駕駛室預覽裏目測選定：主畫面三欄、側欄兩個應用。
  { layout: 'man-lions-24', profile: { name: "MAN Lion's Coach (2024)", oemStrip: null, scale: 1.2, recents: 2 } },
]

/**
 * 所有畫面的側欄按鈕倍率：先是平板的兩倍（小得手指按不到），其後推廣
 * 到所有畫面（整體太小）；兩倍時符號跟側欄應用一樣大，太誇張，定為
 * 1.6——跟平板圖標大四分之一的比例相稱，也接近 CarPlay 的（其主畫面
 * 符號約圖標一半）。
 */
export const SIDEBAR_BUTTONS = 1.6

/** 未調校的畫面：車機佔滿全畫面，佈局隨空間適應。 */
export const FALLBACK_PROFILE: ScreenProfile = { name: 'Default', oemStrip: null, scale: 1 }

/** 遊戲正在畫的那種畫面的設定檔（`layout` 未畫出前為 `null`）。 */
export function screenProfile(layout: ScreenLayoutId | null, truck: TruckInfo | null): ScreenProfile {
  return findProfile(PROFILES, layout, truck)
}

export function findProfile(
  entries: readonly ProfileEntry[],
  layout: ScreenLayoutId | null,
  truck: TruckInfo | null,
): ScreenProfile {
  if (layout === null) return FALLBACK_PROFILE
  const model = truck ? modelId(truck) : null
  let forLayout: ProfileEntry | undefined
  for (const entry of entries) {
    if (entry.layout !== layout) continue
    if (entry.models === undefined) {
      forLayout ??= entry
    } else if (model !== null && entry.models.includes(model)) {
      // 型號專屬條目勝過佈局條目，不論它在表中排第幾。
      return entry.profile
    }
  }
  return forLayout?.profile ?? FALLBACK_PROFILE
}

/** `vehicle.scania.s_2016` 變 `scania.s_2016`（SDK 報告的 id 有時帶前綴、有時不帶）。 */
function modelId(truck: TruckInfo): string {
  return truck.id.replace(/^vehicle\./, '')
}
