import type { ReactNode } from 'react'
import type { Shift } from './editing'

/**
 * 鍵盤的符號圖標，為 YestPlay 自行繪製（不用 SF Symbols）：shift
 * （空心、實心、鎖定）、刪除、地球、收起，以及搜尋與實體鍵盤提示。
 * 全部同一畫布（24 x 24）、線條以 currentColor 著色。
 */

/** 圖標共用外殼：strokeWidth 給定時是線條圖標（無填色），
 * 省略時由內部路徑自行決定填色與描邊（如 shift）。 */
function Glyph({ strokeWidth, children }: { strokeWidth?: string; children: ReactNode }) {
  if (strokeWidth === undefined) {
    return (
      <svg viewBox="0 0 24 24" aria-hidden="true">
        {children}
      </svg>
    )
  }
  return (
    <svg viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" strokeWidth={strokeWidth}>
      {children}
    </svg>
  )
}

export function ShiftGlyph({ shift }: { shift: Shift }) {
  const filled = shift !== 'off'
  const locked = shift === 'locked'
  return (
    <Glyph>
      <path
        d={locked ? 'M12 3 3.5 11.5H8V16h8v-4.5h4.5Z' : 'M12 3.5 3.5 12.5H8V20h8v-7.5h4.5Z'}
        fill={filled ? 'currentColor' : 'none'}
        stroke="currentColor"
        strokeWidth="1.9"
        strokeLinejoin="round"
      />
      {locked && <rect x="8" y="18.5" width="8" height="2.2" rx="1" fill="currentColor" />}
    </Glyph>
  )
}

export function DeleteGlyph() {
  return (
    <Glyph strokeWidth="1.9">
      <path d="M8.5 5H20a1.5 1.5 0 0 1 1.5 1.5v11A1.5 1.5 0 0 1 20 19H8.5L2.5 12Z" strokeLinejoin="round" />
      <path d="m11 9 6 6m0-6-6 6" strokeLinecap="round" />
    </Glyph>
  )
}

export function GlobeGlyph() {
  return (
    <Glyph strokeWidth="1.8">
      <circle cx="12" cy="12" r="8.5" />
      <path d="M3.5 12h17M12 3.5c3 3.2 3 13.8 0 17M12 3.5c-3 3.2-3 13.8 0 17" />
    </Glyph>
  )
}

export function HideGlyph() {
  return (
    <Glyph strokeWidth="1.8">
      <rect x="3" y="4" width="18" height="11" rx="2" />
      <path d="M6.5 7.5h1m2.5 0h1m2.5 0h1m2.5 0h.5m-10.5 3.5h11" strokeLinecap="round" />
      <path d="m9 18 3 2.5 3-2.5" strokeLinecap="round" strokeLinejoin="round" />
    </Glyph>
  )
}

export function SearchGlyph() {
  return (
    <Glyph strokeWidth="2.4">
      <circle cx="10.5" cy="10.5" r="6.5" />
      <path d="m15.5 15.5 5.5 5.5" strokeLinecap="round" />
    </Glyph>
  )
}

export function KeysGlyph() {
  return (
    <Glyph strokeWidth="1.8">
      <rect x="2" y="6" width="20" height="12" rx="2.5" />
      <path d="M5.5 9.5h1m2.5 0h1m2.5 0h1m2.5 0h2.5m-13 3h1m2.5 0h1m2.5 0h1m2.5 0h1M8 15.5h8" strokeLinecap="round" />
    </Glyph>
  )
}
