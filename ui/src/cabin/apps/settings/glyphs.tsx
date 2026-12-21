import type { ReactNode } from 'react'

/**
 * 設定頁的圖示，全部自家以幾何線條繪製。
 *
 * 列首的色塊統一走深青色調（由呼叫端上色），圖示本身只用白色線條：
 * 統一線寬、圓頭圓角，個別圖示只以形狀區分，不靠顏色。
 * 箭咀、勾號與太陽不在色塊上，改跟隨所在文字的顏色。
 */

/** 色塊圖示的共用外殼：24 格畫布，佔色塊七成，白線無填色。 */
function TileGlyph({ children }: { children: ReactNode }) {
  return (
    <svg
      viewBox="0 0 24 24"
      width="70%"
      height="70%"
      fill="none"
      stroke="#fff"
      strokeWidth="1.9"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden
    >
      {children}
    </svg>
  )
}

/** 外觀：圓圈右半填白、左半留空，一眼分出淺色與深色。 */
export function AppearanceGlyph() {
  return (
    <TileGlyph>
      <circle cx="12" cy="12" r="7.6" />
      <path d="M12 4.4a7.6 7.6 0 0 1 0 15.2Z" fill="#fff" stroke="none" />
    </TileGlyph>
  )
}

/** 牆紙：一幅小畫——畫框、山線與右上角的太陽。 */
export function WallpaperGlyph() {
  return (
    <TileGlyph>
      <rect x="3.6" y="5" width="16.8" height="14" rx="2.4" />
      <path d="M3.6 16.4 9 11l3.4 3.2 2.6-2.4 5.4 4.6" />
      <circle cx="16.4" cy="8.8" r="1.5" fill="#fff" stroke="none" />
    </TileGlyph>
  )
}

/** 儀表板：上方一條橫卡，下方兩張並排小卡。 */
export function DashboardGlyph() {
  return (
    <TileGlyph>
      <rect x="3.8" y="4.2" width="16.4" height="6.4" rx="2" />
      <rect x="3.8" y="13.4" width="7.6" height="6.4" rx="2" />
      <rect x="12.6" y="13.4" width="7.6" height="6.4" rx="2" />
    </TileGlyph>
  )
}

/** 正在播放：一張唱片，外圈、內圈與中心軸點。 */
export function NowPlayingGlyph() {
  return (
    <TileGlyph>
      <circle cx="12" cy="12" r="8" />
      <circle cx="12" cy="12" r="3.4" />
      <circle cx="12" cy="12" r="0.9" fill="#fff" stroke="none" />
      <path d="M6.4 8.2a6.4 6.4 0 0 1 2.4-2" />
    </TileGlyph>
  )
}

/** 聲音：喇叭筒身，右邊兩道向外擴散的聲波弧。 */
export function SoundGlyph() {
  return (
    <TileGlyph>
      <path d="M4 9.6v4.8h3.2L12 18.6V5.4L7.2 9.6Z" fill="#fff" stroke="none" />
      <path d="M15.4 9.4a3.8 3.8 0 0 1 0 5.2" />
      <path d="M18.2 6.8a7.4 7.4 0 0 1 0 10.4" />
    </TileGlyph>
  )
}

/** 日期與時間：錶面加四個刻度點，時分針指向四時正。 */
export function ClockGlyph() {
  return (
    <TileGlyph>
      <circle cx="12" cy="12" r="8" />
      <path d="M12 7.4V12l3.4 2" />
      <circle cx="12" cy="5.9" r="0.8" fill="#fff" stroke="none" />
      <circle cx="18.1" cy="12" r="0.8" fill="#fff" stroke="none" />
      <circle cx="12" cy="18.1" r="0.8" fill="#fff" stroke="none" />
      <circle cx="5.9" cy="12" r="0.8" fill="#fff" stroke="none" />
    </TileGlyph>
  )
}

/** 可開啟下一頁的列尾箭咀；`back` 時水平翻轉，作返回箭咀用。 */
export function ChevronGlyph({ back = false }: { back?: boolean }) {
  return (
    <svg
      viewBox="0 0 12 20"
      width="12"
      height="20"
      fill="none"
      stroke="currentColor"
      strokeWidth="2.4"
      strokeLinecap="round"
      strokeLinejoin="round"
      style={back ? { transform: 'scaleX(-1)' } : undefined}
      aria-hidden
    >
      <path d="M3.6 3.2 9.4 10l-5.8 6.8" />
    </svg>
  )
}

/** 已選選項旁的勾號。 */
export function CheckGlyph() {
  return (
    <svg
      viewBox="0 0 24 24"
      width="20"
      height="20"
      fill="none"
      stroke="currentColor"
      strokeWidth="2.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden
    >
      <path d="M4.6 12.8 9.8 17.8 19.4 6.4" />
    </svg>
  )
}

/**
 * 亮度滑桿兩端的太陽：暗端用小太陽（短光芒），亮端傳 `large` 用大太陽。
 * 光芒錯開半格角度排布，圓心留空只描邊，與其他圖示的線條風格一致。
 */
export function SunGlyph({ large = false }: { large?: boolean }) {
  const size = large ? 34 : 24
  const core = large ? 4.4 : 3.4
  const rayFrom = large ? 7.4 : 6
  const rayTo = large ? 10.8 : 8.6
  return (
    <svg
      viewBox="-12 -12 24 24"
      width={size}
      height={size}
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      aria-hidden
    >
      <circle r={core} />
      {Array.from({ length: 8 }, (_, ray) => {
        const angle = ((ray + 0.5) * Math.PI) / 4
        const cos = Math.cos(angle)
        const sin = Math.sin(angle)
        return <line key={ray} x1={cos * rayFrom} y1={sin * rayFrom} x2={cos * rayTo} y2={sin * rayTo} />
      })}
    </svg>
  )
}
