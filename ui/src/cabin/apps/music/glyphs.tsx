import type { ReactNode } from 'react'

/**
 * 音樂圖示集：音樂 app 與儀表板「正在播放」小工具共用。
 * 全部在 24×24 格內自家繪製，分兩種筆觸：
 * - 實心（SolidIcon）：播放控制等主按鈕，形狀粗壯，車機螢幕上
 *   一眼看得清；填色之外再描一圈同色邊，令尖角變圓潤。
 * - 線條（StrokeIcon）：返回、佇列、隨機、重複等次要控制，
 *   圓頭圓角的描邊。
 * 顏色一律跟隨 currentColor，由使用處決定。
 */

interface GlyphProps {
  size: number
}

function SolidIcon({ size, children }: GlyphProps & { children: ReactNode }) {
  return (
    <svg
      viewBox="0 0 24 24"
      width={size}
      height={size}
      fill="currentColor"
      stroke="currentColor"
      strokeWidth={1.6}
      strokeLinejoin="round"
      aria-hidden
    >
      {children}
    </svg>
  )
}

function StrokeIcon({ size, children }: GlyphProps & { children: ReactNode }) {
  return (
    <svg
      viewBox="0 0 24 24"
      width={size}
      height={size}
      fill="none"
      stroke="currentColor"
      strokeWidth={2.2}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden
    >
      {children}
    </svg>
  )
}

// ---------------------------------------------------------------------------
// 播放控制（實心）
// ---------------------------------------------------------------------------

/** 播放：向右的三角。 */
export function PlayGlyph({ size }: GlyphProps) {
  return (
    <SolidIcon size={size}>
      <path d="M8.2 5.1v13.8c0 .8.9 1.3 1.6.9l10.2-6.9c.6-.4.6-1.4 0-1.8L9.8 4.2c-.7-.4-1.6.1-1.6.9Z" />
    </SolidIcon>
  )
}

/** 暫停：兩條直柱。 */
export function PauseGlyph({ size }: GlyphProps) {
  return (
    <SolidIcon size={size}>
      <rect x="6.1" y="5" width="3.9" height="14" rx="1.1" />
      <rect x="14" y="5" width="3.9" height="14" rx="1.1" />
    </SolidIcon>
  )
}

/** 下一首：兩個並排的小三角。 */
export function NextGlyph({ size }: GlyphProps) {
  return (
    <SolidIcon size={size}>
      <path d="M3.4 6.6v10.8c0 .7.8 1.2 1.4.8l7-5.4c.5-.4.5-1.2 0-1.6l-7-5.4c-.6-.4-1.4.1-1.4.8Z" />
      <path d="M12.6 6.6v10.8c0 .7.8 1.2 1.4.8l7-5.4c.5-.4.5-1.2 0-1.6l-7-5.4c-.6-.4-1.4.1-1.4.8Z" />
    </SolidIcon>
  )
}

/** 上一首：下一首水平鏡像，不另畫一份。 */
export function PreviousGlyph({ size }: GlyphProps) {
  return (
    <span style={{ display: 'inline-flex', transform: 'scaleX(-1)' }}>
      <NextGlyph size={size} />
    </span>
  )
}

/** 音符：未有封面時的佔位圖。 */
export function NoteGlyph({ size }: GlyphProps) {
  return (
    <SolidIcon size={size}>
      <path d="M9.4 17.8V6.6l9.4-2v10.9" fill="none" strokeWidth={2} />
      <ellipse cx="6.9" cy="18" rx="2.7" ry="2.1" transform="rotate(-16 6.9 18)" />
      <ellipse cx="16.3" cy="15.7" rx="2.7" ry="2.1" transform="rotate(-16 16.3 15.7)" />
    </SolidIcon>
  )
}

// ---------------------------------------------------------------------------
// 次要控制（線條）
// ---------------------------------------------------------------------------

/** 返回：向左的尖角。 */
export function BackGlyph({ size }: GlyphProps) {
  return (
    <StrokeIcon size={size}>
      <path d="M14.8 4.8 7.6 12l7.2 7.2" />
    </StrokeIcon>
  )
}

/** 佇列：三行清單，左邊各一點。 */
export function QueueGlyph({ size }: GlyphProps) {
  return (
    <StrokeIcon size={size}>
      <path d="M9.4 6.4h10.4M9.4 12h10.4M9.4 17.6h10.4" />
      <circle cx="4.7" cy="6.4" r="0.7" fill="currentColor" />
      <circle cx="4.7" cy="12" r="0.7" fill="currentColor" />
      <circle cx="4.7" cy="17.6" r="0.7" fill="currentColor" />
    </StrokeIcon>
  )
}

/** 隨機播放：兩條交叉的箭頭線。 */
export function ShuffleGlyph({ size }: GlyphProps) {
  return (
    <StrokeIcon size={size}>
      <path d="M3.4 6.9h3.1c4.4 0 5.6 10.2 10 10.2h3.9M3.4 17.1h3.1c1.7 0 2.9-1.5 3.9-3.4M13.6 10.3c1-1.9 2.2-3.4 3.9-3.4h2.9" />
      <path d="m17.9 3.9 2.7 3-2.7 3M17.9 14.1l2.7 3-2.7 3" />
    </StrokeIcon>
  )
}

/** 重複播放的循環箭頭（重複一首共用同一外框）。 */
function RepeatLoop() {
  return (
    <>
      <path d="M4.2 11.2V9.8A3.8 3.8 0 0 1 8 6h11.8M19.8 12.8v1.4A3.8 3.8 0 0 1 16 18H4.2" />
      <path d="m16.9 3.1 2.9 2.9-2.9 2.9M7.1 15.1 4.2 18l2.9 2.9" />
    </>
  )
}

export function RepeatGlyph({ size }: GlyphProps) {
  return (
    <StrokeIcon size={size}>
      <RepeatLoop />
    </StrokeIcon>
  )
}

/** 重複一首：循環箭頭中間加個「1」。 */
export function RepeatOneGlyph({ size }: GlyphProps) {
  return (
    <StrokeIcon size={size}>
      <RepeatLoop />
      <path d="M10.9 10.4 12.3 9.5v4.8" strokeWidth={1.8} />
    </StrokeIcon>
  )
}

/** 剔號。 */
export function CheckGlyph({ size }: GlyphProps) {
  return (
    <StrokeIcon size={size}>
      <path d="m4.8 12.8 4.7 4.7L19.2 7.2" />
    </StrokeIcon>
  )
}

/** 關閉：交叉。 */
export function CloseGlyph({ size }: GlyphProps) {
  return (
    <StrokeIcon size={size}>
      <path d="m6.2 6.2 11.6 11.6M17.8 6.2 6.2 17.8" />
    </StrokeIcon>
  )
}

/** 新增：加號。 */
export function PlusGlyph({ size }: GlyphProps) {
  return (
    <StrokeIcon size={size}>
      <path d="M12 5.2v13.6M5.2 12h13.6" />
    </StrokeIcon>
  )
}

/** 向右尖角。 */
export function ChevronRightGlyph({ size }: GlyphProps) {
  return (
    <StrokeIcon size={size}>
      <path d="m9.2 4.8 7.2 7.2-7.2 7.2" />
    </StrokeIcon>
  )
}

/** 向下尖角。 */
export function ChevronDownGlyph({ size }: GlyphProps) {
  return (
    <StrokeIcon size={size}>
      <path d="m4.8 9.2 7.2 7.2 7.2-7.2" />
    </StrokeIcon>
  )
}

/** 搜尋：放大鏡。 */
export function SearchGlyph({ size }: GlyphProps) {
  return (
    <StrokeIcon size={size}>
      <circle cx="10.4" cy="10.4" r="6.1" />
      <path d="m15 15 5.2 5.2" />
    </StrokeIcon>
  )
}

/** 篩選：三條愈來愈短的橫線。 */
export function FilterGlyph({ size }: GlyphProps) {
  return (
    <StrokeIcon size={size}>
      <path d="M4.2 6.8h15.6M7.2 12h9.6M10.2 17.2h3.6" />
    </StrokeIcon>
  )
}

/** 更多：三點橫排。 */
export function MoreGlyph({ size }: GlyphProps) {
  return (
    <SolidIcon size={size}>
      <circle cx="5.2" cy="12" r="1.6" />
      <circle cx="12" cy="12" r="1.6" />
      <circle cx="18.8" cy="12" r="1.6" />
    </SolidIcon>
  )
}

// ---------------------------------------------------------------------------
// Apple Music 各頁（自家繪製，取其神態）
// ---------------------------------------------------------------------------

/** 首頁：一間屋；選中時填實。 */
export function HomeGlyph({ size, on = false }: GlyphProps & { on?: boolean }) {
  if (on) {
    return (
      <SolidIcon size={size}>
        <path d="M4.1 11 12 3.9 19.9 11v8a1.4 1.4 0 0 1-1.4 1.4h-3.4v-5.3H9.9v5.3H5.5A1.4 1.4 0 0 1 4.1 19Z" />
      </SolidIcon>
    )
  }
  return (
    <StrokeIcon size={size}>
      <path d="M4.4 11 12 4.2l7.6 6.8v7.8a1.3 1.3 0 0 1-1.3 1.3h-3.2v-5.2H9.9v5.2H5.7A1.3 1.3 0 0 1 4.4 18.8Z" />
    </StrokeIcon>
  )
}

/** 新作：四格磚；選中時填實，未選中只描邊並略縮。 */
export function NewGlyph({ size, on = false }: GlyphProps & { on?: boolean }) {
  const origins = [4, 13]
  const tiles = origins.flatMap((y) => origins.map((x) => ({ x, y })))
  if (on) {
    return (
      <SolidIcon size={size}>
        {tiles.map(({ x, y }) => (
          <rect key={`${x}-${y}`} x={x} y={y} width="7" height="7" rx="1.9" />
        ))}
      </SolidIcon>
    )
  }
  return (
    <StrokeIcon size={size}>
      {tiles.map(({ x, y }) => (
        <rect key={`${x}-${y}`} x={x + 0.35} y={y + 0.35} width="6.3" height="6.3" rx="1.7" />
      ))}
    </StrokeIcon>
  )
}

/** 電台：中心一點，兩側各兩道電波弧。 */
export function RadioGlyph({ size }: GlyphProps) {
  return (
    <StrokeIcon size={size}>
      <circle cx="12" cy="12" r="1.5" fill="currentColor" />
      <path d="M8.6 15.4a4.8 4.8 0 0 1 0-6.8M15.4 8.6a4.8 4.8 0 0 1 0 6.8" />
      <path d="M5.8 18.2a8.8 8.8 0 0 1 0-12.4M18.2 5.8a8.8 8.8 0 0 1 0 12.4" />
    </StrokeIcon>
  )
}

/** 資料庫：疊起的方形上有一枚音符。 */
export function LibraryGlyph({ size }: GlyphProps) {
  return (
    <StrokeIcon size={size}>
      <path d="M6.8 3.9h10.4M5.4 6.4h13.2" strokeWidth={1.8} />
      <rect x="4" y="8.9" width="16" height="11.5" rx="2.5" strokeWidth={2} />
      <path d="M11 17.4v-5.5l4.2-1v4.2" strokeWidth={1.6} />
      <circle cx="9.8" cy="17.5" r="1.35" fill="currentColor" stroke="none" />
      <circle cx="14" cy="15.2" r="1.35" fill="currentColor" stroke="none" />
    </StrokeIcon>
  )
}

/** 格狀檢視：四個小方格。 */
export function GridGlyph({ size }: GlyphProps) {
  const origins = [4.3, 13.4]
  return (
    <StrokeIcon size={size}>
      {origins.flatMap((y) =>
        origins.map((x) => <rect key={`${x}-${y}`} x={x} y={y} width="6.3" height="6.3" rx="1.5" strokeWidth={1.8} />),
      )}
    </StrokeIcon>
  )
}

/** 清單檢視：三行加左邊小點。 */
export function ListGlyph({ size }: GlyphProps) {
  return (
    <StrokeIcon size={size}>
      <path d="M9.3 6.4h10.5M9.3 12h10.5M9.3 17.6h10.5" strokeWidth={1.8} />
      <circle cx="4.8" cy="6.4" r="0.55" fill="currentColor" />
      <circle cx="4.8" cy="12" r="0.55" fill="currentColor" />
      <circle cx="4.8" cy="17.6" r="0.55" fill="currentColor" />
    </StrokeIcon>
  )
}

/** 全部：清單線條旁加一枚音符。 */
export function AllGlyph({ size }: GlyphProps) {
  return (
    <StrokeIcon size={size}>
      <path d="M3.8 6.9h8.7M3.8 12h6.7M3.8 17.1h4.7" strokeWidth={1.8} />
      <path d="M15.8 17.9V7.8l4.3-1.1" strokeWidth={1.8} />
      <circle cx="14.3" cy="18" r="1.55" fill="currentColor" stroke="none" />
    </StrokeIcon>
  )
}

/** 未有頭像的帳戶：一個人形。 */
export function PersonGlyph({ size }: GlyphProps) {
  return (
    <SolidIcon size={size}>
      <circle cx="12" cy="8" r="3.5" />
      <path d="M5.1 19.4c.3-3.4 3.3-5.6 6.9-5.6s6.6 2.2 6.9 5.6c.1.6-.4 1-1 1H6.1c-.6 0-1.1-.4-1-1Z" />
    </SolidIcon>
  )
}

/** 我的最愛：星形；已收藏時填實。 */
export function StarGlyph({ size, on = false }: GlyphProps & { on?: boolean }) {
  const outline = 'M12 3.4l2.6 5.5 6 .8-4.4 4.2 1.1 5.9L12 17l-5.3 2.8 1.1-5.9L3.4 9.7l6-.8Z'
  if (on) {
    return (
      <SolidIcon size={size}>
        <path d={outline} />
      </SolidIcon>
    )
  }
  return (
    <StrokeIcon size={size}>
      <path d={outline} strokeWidth={1.9} />
    </StrokeIcon>
  )
}

/** 歌詞：對話泡，裏面兩道引號筆畫。 */
export function LyricsGlyph({ size }: GlyphProps) {
  return (
    <StrokeIcon size={size}>
      <path
        d="M6.8 4.2h10.4A3.6 3.6 0 0 1 20.8 7.8v5.6a3.6 3.6 0 0 1-3.6 3.6H12l-4.4 3.2v-3.2h-.8A3.6 3.6 0 0 1 3.2 13.4V7.8A3.6 3.6 0 0 1 6.8 4.2Z"
        strokeWidth={1.9}
      />
      <path d="M10.1 8.4c-.9.7-1.4 1.6-1.5 2.9M15.1 8.4c-.9.7-1.4 1.6-1.5 2.9" strokeWidth={2} />
    </StrokeIcon>
  )
}

/**
 * 音量喇叭：聲浪道數隨音量增減——靜音時是交叉，
 * 其餘至少一道，過三分一加第二道，過三分二加第三道。
 */
export function SpeakerGlyph({ size, volume }: GlyphProps & { volume: number }) {
  return (
    <svg viewBox="0 0 24 24" width={size} height={size} aria-hidden>
      <path
        d="M4 9.7h2.9l4.4-3.9v12.4l-4.4-3.9H4Z"
        fill="currentColor"
        stroke="currentColor"
        strokeWidth={1.4}
        strokeLinejoin="round"
      />
      <g fill="none" stroke="currentColor" strokeWidth={2} strokeLinecap="round">
        {volume === 0 ? (
          <path d="m15.2 9.7 4.8 4.6M20 9.7l-4.8 4.6" />
        ) : (
          <>
            <path d="M14.6 9.4a3.8 3.8 0 0 1 0 5.2" />
            {volume > 0.33 && <path d="M17 7a7.1 7.1 0 0 1 0 10" />}
            {volume > 0.66 && <path d="M19.4 4.6a10.4 10.4 0 0 1 0 14.8" />}
          </>
        )}
      </g>
    </svg>
  )
}
