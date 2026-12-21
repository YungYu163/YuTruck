import type { ReactNode } from 'react'

/**
 * YestPlay Spotify 圖示庫（自家重畫）。
 *
 * 全部圖示在 24×24 網格上以基本幾何重新構築：線條刻意加粗、端點圓潤，
 * 令駕駛室小屏幕在行車震動下仍一眼可辨。顏色一律跟隨 currentColor，
 * 只有「已加入／已下載／已驗證」等狀態色是固定語意色。
 * 每個圖示對外只暴露名稱與少量狀態 props，呼叫方不需知道內部畫法。
 */

/* ---------- 共用外殼與筆觸 ---------- */

/** 統一的 svg 外殼：裝飾性圖示不進無障礙樹，標籤由按鈕本身提供。 */
function Glyph({ children, flip = false }: { children: ReactNode; flip?: boolean }) {
  return (
    <svg viewBox="0 0 24 24" aria-hidden="true" style={flip ? { transform: 'scaleX(-1)' } : undefined}>
      {children}
    </svg>
  )
}

/** 線條圖示的共用筆觸：粗線、圓端、圓角接合。 */
const stroke = {
  fill: 'none',
  stroke: 'currentColor',
  strokeWidth: 2.4,
  strokeLinecap: 'round',
  strokeLinejoin: 'round',
} as const

/** 實心圖形共用填色。 */
const solid = { fill: 'currentColor' } as const

/* ---------- 導航列 ---------- */

/** 首頁小屋：啟用時實心，未啟用時只留輪廓，靠填滿與否分狀態。 */
export function HomeGlyph({ on }: { on: boolean }) {
  const roofAndWalls = 'M12 3.2 3.6 10.4V20a1 1 0 0 0 1 1h4.6v-6.2h5.6V21h4.6a1 1 0 0 0 1-1v-9.6Z'
  return (
    <Glyph>{on ? <path d={roofAndWalls} {...solid} /> : <path d={roofAndWalls} {...stroke} strokeWidth={2.1} />}</Glyph>
  )
}

/** 媒體庫：三本直立的書，最後一本斜靠；啟用時線條再加粗一級。 */
export function LibraryGlyph({ on }: { on: boolean }) {
  const spine = on ? 3.1 : 2.2
  return (
    <Glyph>
      <path d="M5 3.4v17.2M10.4 3.4v17.2" {...stroke} strokeWidth={spine} />
      <path d="m15.2 4.4 4.6 15.6" {...stroke} strokeWidth={spine} />
    </Glyph>
  )
}

/** 搜尋放大鏡：圓鏡加斜握柄。 */
export function SearchGlyph() {
  return (
    <Glyph>
      <circle cx="10.6" cy="10.6" r="6.6" {...stroke} />
      <path d="m15.4 15.4 5.2 5.2" {...stroke} strokeWidth={2.7} />
    </Glyph>
  )
}

/** 瀏覽全部：托盤中放一張卡，置於搜尋膠囊末端。 */
export function BrowseGlyph() {
  return (
    <Glyph>
      <path
        d="M4 13.2 6.4 5.4a1 1 0 0 1 1-.7h9.2a1 1 0 0 1 1 .7L20 13.2v6a1.4 1.4 0 0 1-1.4 1.4H5.4A1.4 1.4 0 0 1 4 19.2Z"
        {...stroke}
        strokeWidth={2.1}
      />
      <path d="M4 13.2h4.6l1.1 2.6h4.6l1.1-2.6H20" {...stroke} strokeWidth={2.1} />
    </Glyph>
  )
}

/* ---------- 播放控制 ---------- */

/** 播放三角：尖端微圓，避免在小屏幕上顯得鋒利。 */
export function PlayGlyph() {
  return (
    <Glyph>
      <path
        d="M7.6 4.6v14.8a1.1 1.1 0 0 0 1.7.95l11.8-7.4a1.1 1.1 0 0 0 0-1.9L9.3 3.65a1.1 1.1 0 0 0-1.7.95Z"
        {...solid}
      />
    </Glyph>
  )
}

/** 暫停：兩根粗直柱，間距拉闊以便遠看。 */
export function PauseGlyph() {
  return (
    <Glyph>
      <rect x="5.4" y="3.8" width="4.8" height="16.4" rx="1.4" {...solid} />
      <rect x="13.8" y="3.8" width="4.8" height="16.4" rx="1.4" {...solid} />
    </Glyph>
  )
}

/** 下一首的三角加尾柱；上一首共用同一幾何再水平翻轉，保證兩者對稱。 */
function SkipShape() {
  return (
    <>
      <path d="M4.8 5v14a1 1 0 0 0 1.55.83l10.2-7a1 1 0 0 0 0-1.66l-10.2-7A1 1 0 0 0 4.8 5Z" {...solid} />
      <rect x="17.4" y="3.8" width="3" height="16.4" rx="1.4" {...solid} />
    </>
  )
}

export function NextGlyph() {
  return (
    <Glyph>
      <SkipShape />
    </Glyph>
  )
}

export function PreviousGlyph() {
  return (
    <Glyph flip>
      <SkipShape />
    </Glyph>
  )
}

/** 隨機播放：兩條路徑交叉換位，各自以箭頭收尾。 */
export function ShuffleGlyph() {
  return (
    <Glyph>
      <path d="M2.8 6.8h3c1.9 0 3 .9 4.1 2.5l3.8 5.4c1.1 1.6 2.2 2.5 4.1 2.5h2.4" {...stroke} strokeWidth={2.2} />
      <path d="M2.8 17.2h3c1.3 0 2.3-.5 3.1-1.3M14.9 8.1c.8-.8 1.8-1.3 3.1-1.3h2.4" {...stroke} strokeWidth={2.2} />
      <path d="m17.6 3.9 2.9 2.9-2.9 2.9M17.6 14.3l2.9 2.9-2.9 2.9" {...stroke} strokeWidth={2.2} />
    </Glyph>
  )
}

/** 循環播放：圓角矩形迴路加回箭頭；單曲循環時中央加圓徽與數字 1。 */
export function RepeatGlyph({ one }: { one: boolean }) {
  return (
    <Glyph>
      <path
        d="M6.8 18.6H6a3.4 3.4 0 0 1-3.4-3.4V8.8A3.4 3.4 0 0 1 6 5.4h12a3.4 3.4 0 0 1 3.4 3.4v6.4a3.4 3.4 0 0 1-3.4 3.4h-6.2M14.4 15.9l-2.6 2.7 2.6 2.7"
        {...stroke}
        strokeWidth={2.2}
      />
      {one && (
        <>
          <circle cx="12" cy="12" r="4.5" {...solid} />
          <path
            d="m11.1 10.7 1.3-.9v4.7"
            fill="none"
            stroke="#000"
            strokeWidth={1.6}
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </>
      )}
    </Glyph>
  )
}

/* ---------- 收藏與下載狀態 ---------- */

/** 加入「已按讚歌曲」：未加入是圈中加號，已加入變綠圓白勾（勾以深色壓綠底）。 */
export function AddGlyph({ added }: { added: boolean }) {
  if (added) {
    return (
      <Glyph>
        <circle cx="12" cy="12" r="10" fill="var(--sp-green)" />
        <path
          d="m7.2 12.4 3.2 3.2 6.4-6.8"
          fill="none"
          stroke="#000"
          strokeWidth={2.5}
          strokeLinecap="round"
          strokeLinejoin="round"
        />
      </Glyph>
    )
  }
  return (
    <Glyph>
      <circle cx="12" cy="12" r="9" {...stroke} strokeWidth={2} />
      <path d="M12 7.8v8.4M7.8 12h8.4" {...stroke} strokeWidth={2.2} />
    </Glyph>
  )
}

/** 下載：圈中向下箭頭。 */
export function DownloadGlyph() {
  return (
    <Glyph>
      <circle cx="12" cy="12" r="9" {...stroke} strokeWidth={2} />
      <path d="M12 7.4v8.2M8.6 12.2 12 15.6l3.4-3.4" {...stroke} strokeWidth={2.2} />
    </Glyph>
  )
}

/** 已下載標記：實心圓中深色向下箭頭，顏色由呼叫方決定（通常綠色）。 */
export function DownloadedGlyph() {
  return (
    <Glyph>
      <circle cx="12" cy="12" r="10" {...solid} />
      <path
        d="M12 6.6v9.2M8.2 12.1 12 15.9l3.8-3.8"
        fill="none"
        stroke="#000"
        strokeWidth={2.5}
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </Glyph>
  )
}

/** 「已按讚歌曲」封面用的心形。 */
export function HeartGlyph() {
  return (
    <Glyph>
      <path
        d="M12 20.8S3.2 15.4 3.2 9.6A4.95 4.95 0 0 1 12 6.2a4.95 4.95 0 0 1 8.8 3.4c0 5.8-8.8 11.2-8.8 11.2Z"
        {...solid}
      />
    </Glyph>
  )
}

/** 釘選標記：斜置圖釘，針尖指向左下。 */
export function PinGlyph() {
  return (
    <Glyph>
      <path
        d="M15.6 2.8 21.2 8.4l-2.4.7-3.7 3.7.3 4.4-1.7 1.7-3.8-3.8-4.9 4.9-1.2-1.2 4.9-4.9-3.8-3.8 1.7-1.7 4.4.3 3.7-3.7Z"
        {...solid}
      />
    </Glyph>
  )
}

/* ---------- 通用操作 ---------- */

/** 更多選項：橫排三點。 */
export function MoreGlyph() {
  return (
    <Glyph>
      {[4.6, 12, 19.4].map((cx) => (
        <circle key={cx} cx={cx} cy="12" r="2.2" {...solid} />
      ))}
    </Glyph>
  )
}

/** 返回箭頭（指向左的折線）。 */
export function BackGlyph() {
  return (
    <Glyph>
      <path d="M15.2 4.2 7.4 12l7.8 7.8" {...stroke} strokeWidth={2.8} />
    </Glyph>
  )
}

/** 收起「正在播放」：指向下的折線，暗示面板向下滑走。 */
export function DownGlyph() {
  return (
    <Glyph>
      <path d="m4.2 8.2 7.8 7.8 7.8-7.8" {...stroke} strokeWidth={2.8} />
    </Glyph>
  )
}

/** 關閉叉號。 */
export function CloseGlyph() {
  return (
    <Glyph>
      <path d="m6.2 6.2 11.6 11.6M17.8 6.2 6.2 17.8" {...stroke} strokeWidth={2.5} />
    </Glyph>
  )
}

/* ---------- 正在播放面板工具 ---------- */

/** 播放佇列：首行以播放三角標示，其下橫線代表後續歌曲。 */
export function QueueGlyph() {
  return (
    <Glyph>
      <path d="M3.2 4.2 8.4 7.4 3.2 10.6Z" {...solid} />
      <path d="M11.2 7.4H21M3.2 13.6H21M3.2 19.2H21" {...stroke} strokeWidth={2.2} />
    </Glyph>
  )
}

/** 歌詞：麥克風頭加半圓托架與短柄。 */
export function LyricsGlyph() {
  return (
    <Glyph>
      <rect x="8.9" y="2.8" width="6.2" height="10.4" rx="3.1" {...stroke} strokeWidth={2.2} />
      <path d="M5.6 11a6.4 6.4 0 0 0 12.8 0M12 17.4v3.8" {...stroke} strokeWidth={2.2} />
    </Glyph>
  )
}

/** 音量喇叭：聲浪弧線數目隨音量分三級，靜音時改畫叉號。 */
export function VolumeGlyph({ volume }: { volume: number }) {
  const level = volume === 0 ? 0 : volume < 0.34 ? 1 : volume < 0.67 ? 2 : 3
  const arcs = ['M14.6 9.5a3.5 3.5 0 0 1 0 5', 'M17 7.2a6.7 6.7 0 0 1 0 9.6', 'M19.4 4.9a9.9 9.9 0 0 1 0 14.2']
  return (
    <Glyph>
      <path d="M3.2 9.4h3.4L11.4 5.2v13.6L6.6 14.6H3.2Z" {...solid} strokeLinejoin="round" />
      {level === 0 ? (
        <path d="m15.4 9.4 5.2 5.2m0-5.2-5.2 5.2" {...stroke} strokeWidth={2.2} />
      ) : (
        arcs.slice(0, level).map((d) => <path key={d} d={d} {...stroke} strokeWidth={2.2} />)
      )}
    </Glyph>
  )
}

/* ---------- 媒體庫檢視與排序 ---------- */

/** 格狀檢視：四格封面縮圖。 */
export function GridGlyph() {
  const cells: Array<[number, number]> = [
    [3.4, 3.4],
    [13.6, 3.4],
    [3.4, 13.6],
    [13.6, 13.6],
  ]
  return (
    <Glyph>
      {cells.map(([x, y]) => (
        <rect key={`${x}-${y}`} x={x} y={y} width="7" height="7" rx="1.5" {...stroke} strokeWidth={2.1} />
      ))}
    </Glyph>
  )
}

/** 清單檢視：三條橫線。 */
export function ListGlyph() {
  return (
    <Glyph>
      <path d="M3.8 6h16.4M3.8 12h16.4M3.8 18h16.4" {...stroke} strokeWidth={2.2} />
    </Glyph>
  )
}

/** 排序：上下兩支箭頭並排。 */
export function SortGlyph() {
  return (
    <Glyph>
      <path d="M7.4 20.2V3.8M3.6 7.6 7.4 3.8l3.8 3.8" {...stroke} strokeWidth={2.1} />
      <path d="M16.6 3.8v16.4M12.8 16.4l3.8 3.8 3.8-3.8" {...stroke} strokeWidth={2.1} />
    </Glyph>
  )
}

/* ---------- 身份與播放狀態 ---------- */

/** 已驗證藝人：藍色花邊徽章加白勾。 */
export function VerifiedGlyph() {
  return (
    <Glyph>
      <path
        d="m12 1.6 2.5 1.9 3.1-.3 1.1 3 2.7 1.7-1.1 3 1.1 3-2.7 1.7-1.1 3-3.1-.3L12 22.4l-2.5-2.1-3.1.3-1.1-3-2.7-1.7 1.1-3-1.1-3 2.7-1.7 1.1-3 3.1.3Z"
        fill="#4cb3ff"
      />
      <path
        d="m7.7 12.3 2.9 2.9 5.7-6"
        fill="none"
        stroke="#fff"
        strokeWidth={2.3}
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </Glyph>
  )
}

/**
 * 播放中均衡器：四根直條，動畫由 spotify.css 的 sp-eq 類別驅動；
 * 暫停時只留靜止直條。class 名稱與 DOM 結構是樣式契約，不可改。
 */
export function Equalizer({ playing }: { playing: boolean }) {
  return (
    <span className={playing ? 'sp-eq playing' : 'sp-eq'} aria-hidden="true">
      <i />
      <i />
      <i />
      <i />
    </span>
  )
}

/** 帳戶頭像後備圖：圓頭加肩線輪廓（不顯示真實頭像）。 */
export function PersonGlyph() {
  return (
    <Glyph>
      <circle cx="12" cy="7.6" r="4.4" {...stroke} strokeWidth={2.1} />
      <path d="M3.6 21.2c.7-4.5 4-7.2 8.4-7.2s7.7 2.7 8.4 7.2" {...stroke} strokeWidth={2.1} />
    </Glyph>
  )
}
