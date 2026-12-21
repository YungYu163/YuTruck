import type { ReactNode } from 'react'

/*
 * YestPlay YouTube Music 圖示（自家重畫）。
 * 統一規格：24 單位格、粗線（2.2）、圓頭圓角、跟隨文字顏色；
 * 駕駛時一眼可辨，不依賴細節。filled／saved／one／loud 等狀態
 * 以填色或附加筆畫表達，介面與預設尺寸與既有呼叫完全一致。
 */

type Size = { size?: number }

/** 共用外框：只負責尺寸、無障礙標記與統一筆觸，圖形由各圖示自畫。 */
function Frame({ size, label, children }: { size: number; label?: string; children: ReactNode }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2.2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden={label ? undefined : true}
      role={label ? 'img' : undefined}
      aria-label={label}
      focusable="false"
    >
      {children}
    </svg>
  )
}

/** 應用標記：深青圓盤、冰青環與播放三角，呼應冷鏈車機主題。 */
export function MarkGlyph({ size = 30 }: Size) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden focusable="false">
      <circle cx="12" cy="12" r="10.6" fill="#07303b" />
      <circle cx="12" cy="12" r="10.6" fill="none" stroke="#7fe7dc" strokeWidth="1.6" />
      <circle cx="12" cy="12" r="6.4" fill="none" stroke="#7fe7dc" strokeWidth="1.7" />
      <path d="M10.2 8.9v6.2c0 .8.9 1.3 1.6.9l4.7-3.1c.6-.4.6-1.4 0-1.8l-4.7-3.1c-.7-.4-1.6.1-1.6.9Z" fill="#eefaf8" />
    </svg>
  )
}

export function HomeGlyph({ size = 26, filled = false }: Size & { filled?: boolean }) {
  return (
    <Frame size={size}>
      <path
        d="M4.2 11.1 12 4.3l7.8 6.8M6.3 9.4v9.1c0 .8.6 1.4 1.4 1.4h3v-5.2h2.6v5.2h3c.8 0 1.4-.6 1.4-1.4V9.4"
        fill={filled ? 'currentColor' : 'none'}
      />
      {filled && <path d="M10.7 19.9v-5.2h2.6v5.2" stroke="var(--ytm-bg, #05262e)" />}
    </Frame>
  )
}

export function ExploreGlyph({ size = 26, filled = false }: Size & { filled?: boolean }) {
  return (
    <Frame size={size}>
      <circle cx="12" cy="12" r="8.6" fill={filled ? 'currentColor' : 'none'} />
      <path
        d="m15.7 8.3-1.9 5.5-5.5 1.9 1.9-5.5Z"
        fill={filled ? 'var(--ytm-bg, #05262e)' : 'currentColor'}
        stroke="none"
      />
      <circle cx="12" cy="12" r="1" fill={filled ? 'currentColor' : 'var(--ytm-bg, #05262e)'} stroke="none" />
    </Frame>
  )
}

export function LibraryGlyph({ size = 26, filled = false }: Size & { filled?: boolean }) {
  return (
    <Frame size={size}>
      <path d="M4.4 7.2v11.2c0 .9.7 1.6 1.6 1.6h12.4" />
      <rect x="7.2" y="3.6" width="13" height="14.6" rx="2" fill={filled ? 'currentColor' : 'none'} />
      <path d="M16.8 7.2v5.2M16.8 7.2l-3.4.9v5.1" stroke={filled ? 'var(--ytm-bg, #05262e)' : 'currentColor'} />
      <circle cx="11.7" cy="14.3" r="1.7" fill={filled ? 'var(--ytm-bg, #05262e)' : 'currentColor'} stroke="none" />
    </Frame>
  )
}

export function SearchGlyph({ size = 26 }: Size) {
  return (
    <Frame size={size}>
      <circle cx="10.4" cy="10.4" r="6.2" />
      <path d="m15.2 15.2 5 5" />
    </Frame>
  )
}

export function BackGlyph({ size = 26 }: Size) {
  return (
    <Frame size={size}>
      <path d="M20 12H5.2M11 5.4 4.6 12l6.4 6.6" />
    </Frame>
  )
}

export function CloseGlyph({ size = 24 }: Size) {
  return (
    <Frame size={size}>
      <path d="m6 6 12 12M18 6 6 18" />
    </Frame>
  )
}

export function ChevronDownGlyph({ size = 30 }: Size) {
  return (
    <Frame size={size}>
      <path d="m5 9 7 7 7-7" />
    </Frame>
  )
}

/** 搜尋紀錄：帶回溯箭頭的時鐘。 */
export function HistoryGlyph({ size = 24 }: Size) {
  return (
    <Frame size={size}>
      <path d="M4.6 5.2A8.6 8.6 0 1 1 3.4 13" />
      <path d="M3.4 4.6v5h5M12 7.6V12l3.2 2" />
    </Frame>
  )
}

/** 把建議字詞填入搜尋欄：斜向上的箭頭。 */
export function FillGlyph({ size = 24 }: Size) {
  return (
    <Frame size={size}>
      <path d="M18.6 19.4 7.2 8M6 15.2V5.4h9.8" />
    </Frame>
  )
}

export function PlayGlyph({ size = 26 }: Size) {
  return (
    <Frame size={size}>
      <path d="M8.2 5.6v12.8c0 .9 1 1.5 1.8 1l10-6.4c.7-.5.7-1.5 0-2L10 4.6c-.8-.5-1.8.1-1.8 1Z" fill="currentColor" />
    </Frame>
  )
}

export function PauseGlyph({ size = 26 }: Size) {
  return (
    <Frame size={size}>
      <path d="M8 5.2v13.6M16 5.2v13.6" strokeWidth="3.4" />
    </Frame>
  )
}

export function NextGlyph({ size = 26 }: Size) {
  return (
    <Frame size={size}>
      <path
        d="M5.4 6.4v11.2c0 .9 1 1.5 1.8 1l7.8-5.6c.7-.5.7-1.5 0-2L7.2 5.4c-.8-.5-1.8.1-1.8 1Z"
        fill="currentColor"
      />
      <path d="M18.4 5.4v13.2" strokeWidth="3" />
    </Frame>
  )
}

export function PreviousGlyph({ size = 26 }: Size) {
  return (
    <Frame size={size}>
      <path d="M18.6 6.4v11.2c0 .9-1 1.5-1.8 1L9 13c-.7-.5-.7-1.5 0-2l7.8-5.6c.8-.5 1.8.1 1.8 1Z" fill="currentColor" />
      <path d="M5.6 5.4v13.2" strokeWidth="3" />
    </Frame>
  )
}

export function ShuffleGlyph({ size = 26 }: Size) {
  return (
    <Frame size={size}>
      <path d="M3.6 7h3.1c4.6 0 5.6 10 10.2 10h3.5M3.6 17h3.1c1.7 0 2.9-1.4 4-3.2M13.2 10.2c1.1-1.8 2.3-3.2 4-3.2h3.2" />
      <path d="m17.4 4.2 3.2 2.8-3.2 2.8M17.4 14.2l3.2 2.8-3.2 2.8" />
    </Frame>
  )
}

export function RepeatGlyph({ size = 26, one = false }: Size & { one?: boolean }) {
  return (
    <Frame size={size}>
      <path d="M17.8 8.2A6.4 6.4 0 0 0 6.6 6.4M6.2 15.8a6.4 6.4 0 0 0 11.2 1.8" />
      <path d="M18.2 3.8v4.8h-4.8M5.8 20.2v-4.8h4.8" />
      {one && <path d="M10.6 9.4 12.3 8.2v7.6" strokeWidth="2" />}
    </Frame>
  )
}

/** 讚好：粗線拇指，filled 時整體填色。 */
export function ThumbUpGlyph({ size = 24, filled = false }: Size & { filled?: boolean }) {
  return (
    <Frame size={size}>
      <path
        d="M7.2 20.4H4.6c-.6 0-1-.4-1-1v-8.2c0-.6.4-1 1-1h2.6Zm0 0V10.6l4.7-6.4c.4-.6 1.3-.7 1.9-.2.5.4.7 1 .5 1.7l-.9 3.5h5.2c1 0 1.8.9 1.6 1.9l-1.1 7.2c-.2 1.2-1.2 2.1-2.4 2.1Z"
        fill={filled ? 'currentColor' : 'none'}
      />
    </Frame>
  )
}

export function ThumbDownGlyph({ size = 24, filled = false }: Size & { filled?: boolean }) {
  return (
    <Frame size={size}>
      <g transform="rotate(180 12 12)">
        <path
          d="M7.2 20.4H4.6c-.6 0-1-.4-1-1v-8.2c0-.6.4-1 1-1h2.6Zm0 0V10.6l4.7-6.4c.4-.6 1.3-.7 1.9-.2.5.4.7 1 .5 1.7l-.9 3.5h5.2c1 0 1.8.9 1.6 1.9l-1.1 7.2c-.2 1.2-1.2 2.1-2.4 2.1Z"
          fill={filled ? 'currentColor' : 'none'}
        />
      </g>
    </Frame>
  )
}

/** 儲存至音樂庫：清單加號；已儲存改為勾號。 */
export function SaveGlyph({ size = 24, saved = false }: Size & { saved?: boolean }) {
  return (
    <Frame size={size}>
      <path d="M3.8 6h11.4M3.8 11h11.4M3.8 16h6.4" />
      {saved ? <path d="m14.2 17.2 2.4 2.4 4.4-5" /> : <path d="M17.4 13.8v6.4M14.2 17h6.4" />}
    </Frame>
  )
}

/** 電台：中心點向兩側擴散的聲波。 */
export function RadioGlyph({ size = 24 }: Size) {
  return (
    <Frame size={size}>
      <circle cx="12" cy="12" r="1.6" fill="currentColor" stroke="none" />
      <path d="M8.7 8.7a4.7 4.7 0 0 0 0 6.6M15.3 8.7a4.7 4.7 0 0 1 0 6.6" />
      <path d="M5.9 5.9a8.6 8.6 0 0 0 0 12.2M18.1 5.9a8.6 8.6 0 0 1 0 12.2" />
    </Frame>
  )
}

export function PersonGlyph({ size = 26 }: Size) {
  return (
    <Frame size={size}>
      <circle cx="12" cy="12" r="8.6" />
      <circle cx="12" cy="9.6" r="3" />
      <path d="M5.9 18.6c1.2-2.3 3.4-3.4 6.1-3.4s4.9 1.1 6.1 3.4" />
    </Frame>
  )
}

/** 正在播放：三條圓角聲柱，class 供 CSS 做律動動畫。 */
export function EqualizerGlyph({ size = 20 }: Size) {
  return (
    <Frame size={size}>
      <rect className="ytm-eq-bar" x="4" y="10" width="3.4" height="10" rx="1.7" fill="currentColor" stroke="none" />
      <rect
        className="ytm-eq-bar"
        x="10.3"
        y="4.6"
        width="3.4"
        height="15.4"
        rx="1.7"
        fill="currentColor"
        stroke="none"
      />
      <rect className="ytm-eq-bar" x="16.6" y="13" width="3.4" height="7" rx="1.7" fill="currentColor" stroke="none" />
    </Frame>
  )
}

/** 更多選項：直向三點。 */
export function MoreGlyph({ size = 24 }: Size) {
  return (
    <Frame size={size}>
      <circle cx="12" cy="5.4" r="1.7" fill="currentColor" stroke="none" />
      <circle cx="12" cy="12" r="1.7" fill="currentColor" stroke="none" />
      <circle cx="12" cy="18.6" r="1.7" fill="currentColor" stroke="none" />
    </Frame>
  )
}

/** 下一首播放：清單旁的播放三角。 */
export function PlayNextGlyph({ size = 24 }: Size) {
  return (
    <Frame size={size}>
      <path d="M3.8 5.4h11M3.8 10.4h11M3.8 15.4h6" />
      <path
        d="M14.6 13.8v6.8c0 .8.9 1.3 1.6.9l4.4-3.4c.6-.4.6-1.3 0-1.8l-4.4-3.4c-.7-.4-1.6.1-1.6.9Z"
        fill="currentColor"
      />
    </Frame>
  )
}

/** 加入佇列：清單尾端加號。 */
export function QueueGlyph({ size = 24 }: Size) {
  return (
    <Frame size={size}>
      <path d="M3.8 5.4h13.4M3.8 10.4h13.4M3.8 15.4h8" />
      <path d="M17.2 13.8v6.6M13.9 17.1h6.6" />
    </Frame>
  )
}

/** 專輯：黑膠唱片。 */
export function AlbumGlyph({ size = 24 }: Size) {
  return (
    <Frame size={size}>
      <circle cx="12" cy="12" r="8.4" />
      <circle cx="12" cy="12" r="4.6" />
      <circle cx="12" cy="12" r="1.2" fill="currentColor" stroke="none" />
    </Frame>
  )
}

/** 藝人：頭肩輪廓。 */
export function ArtistGlyph({ size = 24 }: Size) {
  return (
    <Frame size={size}>
      <circle cx="12" cy="8.2" r="3.8" />
      <path d="M4.8 20.2c.9-3.8 3.6-5.6 7.2-5.6s6.3 1.8 7.2 5.6" />
    </Frame>
  )
}

/** 音量：喇叭，loud 時加兩道聲波。 */
export function VolumeGlyph({ size = 24, loud = false }: Size & { loud?: boolean }) {
  return (
    <Frame size={size}>
      <path d="M4.2 9.6v4.8h3.4L13 18.8V5.2L7.6 9.6Z" fill="currentColor" />
      {loud && <path d="M15.8 9.2a4.2 4.2 0 0 1 0 5.6M18.4 6.6a7.8 7.8 0 0 1 0 10.8" />}
    </Frame>
  )
}
