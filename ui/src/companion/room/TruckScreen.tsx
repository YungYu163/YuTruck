import { type CSSProperties, type ReactNode, type RefObject, useEffect, useState } from 'react'

/*
 * 貨車螢幕（B 組自家重寫）：房間裡的一塊玻璃螢幕連邊框，
 * 內嵌即時 YestPlay（demo 模式、已開機），玻璃上可疊加橫幅、掃描光與游標。
 *
 * 注意：iframe 的開啟方式（src／title／tabIndex）是既定邏輯，
 * 本次重寫原封不動，只重組元件結構與註解。
 * class 名（ts-*）與 data 屬性是與樣式表之間的約定，逐一保留。
 */

/**
 * 螢幕在房間中的姿態：
 * hero／final 置中主角、side 退到步驟旁、dive 結尾鑽入、
 * aside 陪伴頁旁側放、full 全尺寸實際操作（教學）。
 */
export type Pose = 'hero' | 'side' | 'final' | 'dive' | 'aside' | 'full'

/** 螢幕上的通知橫幅：標題、可選說明、可選進度（0–1）、可選忙碌轉圈。 */
export interface Banner {
  title: string
  detail?: string
  progress?: number
  busy?: boolean
}

/**
 * 螢幕本體。由外至內：房間光暈（--glow 帶入光色）→ 傾斜層 → 邊框 → 玻璃 → 畫面。
 * 畫面內依序疊放：YestPlay iframe（ready 後淡入）、掃描光（scanning 時）、
 * 通知橫幅，以及呼叫方傳入的額外疊加層 children（以螢幕像素定位）。
 */
export function TruckScreen(props: {
  frame: RefObject<HTMLIFrameElement | null>
  ready: boolean
  pose: Pose
  glow: string
  banner: Banner | null
  scanning?: boolean
  children?: ReactNode
}) {
  const { frame, ready, pose, glow, banner, scanning, children } = props
  return (
    <div className="ts" data-pose={pose} style={{ '--glow': glow } as CSSProperties}>
      <div className="ts-light" />
      <div className="ts-tilt">
        <div className="ts-bezel">
          <div className="ts-glass">
            <div className="ts-frame">
              <iframe
                ref={frame}
                src="/cabin.html?demo&power"
                title="YestPlay"
                tabIndex={-1}
                data-ready={ready || undefined}
              />
              {scanning ? <div className="ts-scan" /> : null}
              <BannerLayer banner={banner} />
              {children}
            </div>
          </div>
        </div>
      </div>
    </div>
  )
}

/** 新訊息到來時，舊文字離場動畫的時長（毫秒），須與樣式表 ts-words-out 一致。 */
const WORDS_OUT_MS = 420

/**
 * 橫幅層的狀態機：
 *  - shown：目前（或最後）顯示的橫幅，banner 變 null 後仍保留，好讓它滑走；
 *  - leaving：新訊息取代舊訊息時，正在離場的舊文字，420ms 後清除；
 *  - messages：訊息換過幾次，每換一次以 a／b 交替 data-give，
 *    令樣式表重新播放橫幅的輕微「讓位」動畫（同名重播不會觸發，故要交替）。
 *
 * 判定「新訊息」只看標題：標題不同才算換訊息（舊字離場、新字入場）；
 * 標題相同只是更新（例如地圖百分比），直接換內容、不播動畫。
 * 狀態在渲染期間同步調整（React 允許的 render-phase update），避免多一幀閃爍。
 */
function BannerLayer({ banner }: { banner: Banner | null }) {
  const [shown, setShown] = useState(banner)
  const [leaving, setLeaving] = useState<Banner | null>(null)
  const [messages, setMessages] = useState(0)

  if (banner && banner !== shown) {
    if (shown && banner.title !== shown.title) {
      setLeaving(shown)
      setMessages((count) => count + 1)
    }
    setShown(banner)
  }

  useEffect(() => {
    if (!leaving) return
    const timer = window.setTimeout(() => setLeaving(null), WORDS_OUT_MS)
    return () => window.clearTimeout(timer)
  }, [leaving])

  // 顯示內容優先用最新 banner；banner 已收起時用 shown 播完滑走動畫。
  const text = banner ?? shown
  const give = messages ? (messages % 2 ? 'a' : 'b') : undefined

  return (
    <div className="ts-banner" data-open={banner ? '' : undefined} data-give={give}>
      {text ? (
        <>
          <img src="/yestplay.svg" alt="" />
          <div className="ts-banner-words">
            {leaving ? <BannerText banner={leaving} leaving /> : null}
            <BannerText key={text.title} banner={text} entering={messages > 0} />
          </div>
          {text.busy ? <span className="ts-busy" /> : null}
        </>
      ) : null}
    </div>
  )
}

/**
 * 橫幅的一組文字：標題、說明、進度條。
 * leaving 者標記離場並對輔助技術隱藏；entering 者（且非離場）標記入場。
 * 進度條寬度以整數百分比輸出。
 */
function BannerText(props: { banner: Banner; leaving?: boolean; entering?: boolean }) {
  const { banner, leaving, entering } = props
  return (
    <div
      className="ts-banner-text"
      data-leaving={leaving || undefined}
      data-entering={(entering && !leaving) || undefined}
      aria-hidden={leaving || undefined}
    >
      <b>{banner.title}</b>
      {banner.detail ? <span>{banner.detail}</span> : null}
      {banner.progress !== undefined ? (
        <i className="ts-banner-bar">
          <i style={{ width: `${Math.round(banner.progress * 100)}%` }} />
        </i>
      ) : null}
    </div>
  )
}

/**
 * 玻璃上的游標：以 transform 平移到螢幕像素座標 (x, y)，
 * pressing／visible 分別控制按下與可見狀態的旗標。
 */
export function GlassCursor(props: { x: number; y: number; pressing: boolean; visible: boolean }) {
  const { x, y, pressing, visible } = props
  return (
    <div
      className="ts-cursor"
      data-pressing={pressing || undefined}
      data-visible={visible || undefined}
      style={{ transform: `translate(${x}px, ${y}px)` }}
    >
      <i />
    </div>
  )
}
