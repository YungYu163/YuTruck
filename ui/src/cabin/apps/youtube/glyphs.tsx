// YestPlay YouTube 圖示：全部以 24×24 格線自行繪製，線條偏粗，
// 駕駛室小螢幕上也要一眼看清。圖示只作裝飾，讀屏名稱由按鈕本身提供。

import type { ReactNode } from 'react'

/** 共用畫布：統一 viewBox 與無障礙隱藏，各圖示只交出自己的圖形。 */
function Canvas({ children }: { children: ReactNode }) {
  return (
    <svg viewBox="0 0 24 24" aria-hidden="true">
      {children}
    </svg>
  )
}

/** 線條圖示的共用筆觸：圓頭圓角，避免尖角在小尺寸下糊成一團。 */
const stroke = {
  fill: 'none',
  stroke: 'currentColor',
  strokeLinecap: 'round',
  strokeLinejoin: 'round',
} as const

/** 歷史紀錄：逆時針弧線配時鐘指針。 */
export function HistoryGlyph() {
  return (
    <Canvas>
      <path d="M5.2 5.6A8 8 0 1 1 4 12" {...stroke} strokeWidth="2" />
      <path d="M4.8 2.8v3.4h3.4" {...stroke} strokeWidth="2" />
      <path d="M12 8.2V12l2.8 1.9" {...stroke} strokeWidth="2" />
    </Canvas>
  )
}

/** 把建議填回搜尋欄：指向左上的箭頭。 */
export function FillGlyph() {
  return (
    <Canvas>
      <path d="M18 18 7.5 7.5M7.2 13.5v-6.3h6.3" {...stroke} strokeWidth="2.2" />
    </Canvas>
  )
}

/** 關閉／忘記：一個交叉。 */
export function CloseGlyph() {
  return (
    <Canvas>
      <path d="m6.5 6.5 11 11M17.5 6.5l-11 11" {...stroke} strokeWidth="2.2" />
    </Canvas>
  )
}

/** 返回上一頁：粗身左向尖角。 */
export function BackGlyph() {
  return (
    <Canvas>
      <path d="m14.5 4.5-7.5 7.5 7.5 7.5" {...stroke} strokeWidth="2.8" />
    </Canvas>
  )
}

/** 播放：圓角實心三角。 */
export function PlayGlyph() {
  return (
    <Canvas>
      <path d="M8.2 5.2c0-.9 1-1.5 1.8-1L19 10.6c.8.5.8 1.6 0 2.1l-9 5.7c-.8.5-1.8-.1-1.8-1Z" fill="currentColor" />
    </Canvas>
  )
}

/** 暫停：兩條直柱。 */
export function PauseGlyph() {
  return (
    <Canvas>
      <rect x="5.8" y="4.8" width="4.2" height="14.4" rx="1.6" fill="currentColor" />
      <rect x="14" y="4.8" width="4.2" height="14.4" rx="1.6" fill="currentColor" />
    </Canvas>
  )
}

/** 重播：逆時針圓弧箭頭（不帶指針，與歷史紀錄分開）。 */
export function ReplayGlyph() {
  return (
    <Canvas>
      <path d="M5.4 6A7.6 7.6 0 1 1 4.4 12" {...stroke} strokeWidth="2.4" />
      <path d="M5 2.6v4h4" {...stroke} strokeWidth="2.4" />
    </Canvas>
  )
}

/** 上一首：直柱加向左三角。 */
export function PreviousGlyph() {
  return (
    <Canvas>
      <rect x="5.4" y="5.4" width="2.8" height="13.2" rx="1.2" fill="currentColor" />
      <path
        d="M18.6 6.2v11.6c0 .8-.9 1.3-1.6.9l-8-5.8c-.6-.4-.6-1.4 0-1.8l8-5.8c.7-.5 1.6 0 1.6.9Z"
        fill="currentColor"
      />
    </Canvas>
  )
}

/** 下一首：向右三角加直柱。 */
export function NextGlyph() {
  return (
    <Canvas>
      <path d="M5.4 6.2v11.6c0 .8.9 1.3 1.6.9l8-5.8c.6-.4.6-1.4 0-1.8L7 5.3c-.7-.5-1.6 0-1.6.9Z" fill="currentColor" />
      <rect x="15.8" y="5.4" width="2.8" height="13.2" rx="1.2" fill="currentColor" />
    </Canvas>
  )
}

/** 音量：喇叭加聲波；靜音時聲波換成交叉。 */
export function VolumeGlyph({ muted }: { muted: boolean }) {
  return (
    <Canvas>
      <path d="M3.8 9.6v4.8h3.4l4.6 3.8V5.8L7.2 9.6Z" fill="currentColor" />
      {muted ? (
        <path d="m15.2 9.4 5.2 5.2M20.4 9.4l-5.2 5.2" {...stroke} strokeWidth="2" />
      ) : (
        <path d="M15.2 9.2a4.2 4.2 0 0 1 0 5.6M17.8 6.6a8 8 0 0 1 0 10.8" {...stroke} strokeWidth="2" />
      )}
    </Canvas>
  )
}

/** 帳戶／登入：頭像圓圈加肩線，外加一圈邊框。 */
export function PersonGlyph() {
  return (
    <Canvas>
      <circle cx="12" cy="12" r="9.2" {...stroke} strokeWidth="1.9" />
      <circle cx="12" cy="9.8" r="3.1" {...stroke} strokeWidth="1.9" />
      <path d="M5.9 18.6a7 7 0 0 1 12.2 0" {...stroke} strokeWidth="1.9" />
    </Canvas>
  )
}

/** 全螢幕：四角向外展開的折線。 */
export function FullScreenGlyph() {
  return (
    <Canvas>
      <path
        d="M9 3.8H4.6a.8.8 0 0 0-.8.8V9M15 3.8h4.4a.8.8 0 0 1 .8.8V9
           M20.2 15v4.4a.8.8 0 0 1-.8.8H15M9 20.2H4.6a.8.8 0 0 1-.8-.8V15"
        {...stroke}
        strokeWidth="2.3"
      />
    </Canvas>
  )
}

/** 播放清單：三條清單線，右下角一顆播放三角。 */
export function QueueGlyph() {
  return (
    <Canvas>
      <path d="M3.8 6.6h11.4M3.8 11.6h11.4M3.8 16.6h6.6" {...stroke} strokeWidth="2.1" />
      <path d="M15.8 13.8v6.4l5-3.2Z" fill="currentColor" />
    </Canvas>
  )
}

/** 字幕：圓角方框內兩個開口向右的弧。 */
export function CaptionsGlyph() {
  return (
    <Canvas>
      <rect x="2.2" y="5" width="19.6" height="14" rx="3.4" {...stroke} strokeWidth="2" />
      <path d="M10.8 9.9a2.6 2.6 0 1 0 0 4.2M17.8 9.9a2.6 2.6 0 1 0 0 4.2" {...stroke} strokeWidth="2" />
    </Canvas>
  )
}

/** 設定：齒輪，以輻條加中心圓自家拼出，不用現成齒形路徑。 */
export function SettingsGlyph() {
  return (
    <Canvas>
      <path
        d="M12 2.6v3.2M12 18.2v3.2M2.6 12h3.2M18.2 12h3.2M5.4 5.4l2.3 2.3M16.3 16.3l2.3 2.3
           M18.6 5.4l-2.3 2.3M7.7 16.3l-2.3 2.3"
        {...stroke}
        strokeWidth="2.4"
      />
      <circle cx="12" cy="12" r="3.6" {...stroke} strokeWidth="2" />
    </Canvas>
  )
}

/** 已選定：粗身剔號。 */
export function CheckGlyph() {
  return (
    <Canvas>
      <path d="m4.6 12.8 4.8 4.8L19.4 6.8" {...stroke} strokeWidth="2.6" />
    </Canvas>
  )
}
