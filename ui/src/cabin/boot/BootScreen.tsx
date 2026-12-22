import { type CSSProperties, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { postToHost } from '../../shared/host'
import type { PowerPhase } from '../state/power'
import { useLive } from '../state/store'
import { logoBrands } from './brand'
import './boot.css'

/**
 * 電源進入 `on` 之前的全屏開機畫面（見 state/power.ts）：
 * - `splash`：貨車自身的開機畫面，黑底品牌標誌。
 * - `connecting`：YestPlay 介紹動畫，Y 標記先出現，然後「YestPlay」由它向右展開。
 * - `off`：全黑（電器關閉時遊戲本來也會隱藏畫面）。
 */
export function BootScreen({ phase }: { phase: Exclude<PowerPhase, 'on'> }) {
  return (
    <div className={`boot boot-${phase}`} aria-hidden>
      {phase === 'splash' && <BrandSplash />}
      {phase === 'connecting' && <YestPlayIntro />}
    </div>
  )
}

interface LogoCandidate {
  src: string
  /** 以原有顏色顯示；否則繪成白色剪影，如大多數貨車開機畫面。 */
  color: boolean
}

/**
 * 每個品牌 id 依序嘗試的標誌檔案：`scania.color.png` 保留原色（細節靠顏色呈現的
 * 標誌，如 Scania 的獅鷲）；`daf.svg` 或 `daf.png` 則繪成白色。後綴與是否原色成對。
 */
const LOGO_VARIANTS: ReadonlyArray<{ suffix: string; color: boolean }> = [
  { suffix: '.color.svg', color: true },
  { suffix: '.color.png', color: true },
  { suffix: '.svg', color: false },
  { suffix: '.png', color: false },
]

/**
 * 依序嘗試的貨車標誌檔案，以品牌 id 命名（先是車輛自身的品牌，再是改裝車輛所屬的
 * 遊戲內建品牌，見 `logoBrands`）。
 */
function logoCandidates(brandId: string, brand: string): LogoCandidate[] {
  return logoBrands(brandId, brand).flatMap((id) =>
    LOGO_VARIANTS.map(({ suffix, color }) => ({ src: `/brand-logos/${id}${suffix}`, color })),
  )
}

/**
 * 貨車品牌的標誌。標誌屬各廠商商標，故放在倉庫之外（`public/brand-logos`，已列入
 * git 忽略）；某品牌沒有標誌檔時，改以品牌名稱字標顯示。
 */
function BrandSplash() {
  const truck = useLive((state) => state.truck)
  const [attempt, setAttempt] = useState(0)
  // 供主機啟動記錄：標誌出現在頁面上的時刻。
  useEffect(() => {
    if (truck) postToHost({ type: 'startup', stage: 'truck logo shown' })
  }, [truck])
  if (!truck) return null

  const candidates = logoCandidates(truck.brandId, truck.brand)
  const current = attempt < candidates.length ? candidates[attempt] : null
  return (
    <div className="boot-brand">
      {current ? (
        <img
          key={current.src}
          className={current.color ? 'boot-brand-logo color' : 'boot-brand-logo'}
          src={current.src}
          alt=""
          onError={() => setAttempt((tried) => tried + 1)}
        />
      ) : (
        <span className="boot-brand-wordmark">{truck.brand}</span>
      )}
    </div>
  )
}

/**
 * Y 標記在畫面中央縮放出現，然後向左滑動，同時「YestPlay」由它向右展開，最後兩者
 * 居中成對。標記的起始偏移是文字所加寬度的一半，在首次繪製前量度（網頁字體載入後
 * 再量一次），令標記不論字體如何渲染都準確由中央出發。
 */
function YestPlayIntro() {
  const wordmark = useRef<HTMLSpanElement>(null)
  const [shift, setShift] = useState(0)

  useLayoutEffect(() => {
    const element = wordmark.current
    if (!element) return
    const measure = () => {
      const gap = parseFloat(getComputedStyle(element.parentElement!).columnGap) || 0
      setShift((element.offsetWidth + gap) / 2)
    }
    measure()
    // 網頁字體到位後再量一次：後備字體的寬度不同。
    let active = true
    document.fonts.ready.then(() => active && measure())
    return () => {
      active = false
    }
  }, [])

  return (
    <div className="boot-intro" style={{ '--mark-shift': `${shift}px` } as CSSProperties}>
      <span className="boot-intro-mark">
        <img src="/yestplay.svg" alt="" />
      </span>
      <span ref={wordmark} className="boot-intro-wordmark">
        YestPlay
      </span>
    </div>
  )
}
