import { type PointerEvent, useEffect, useRef, useState } from 'react'
import { Button, Panel } from '../room/parts'
import { useWords } from '../room/room'
import { GLOW, useScreen } from '../room/screen'
import { useKeyName } from '../keys'
import type { KeyCode } from '../useSettings'
import type { CompanionWords } from './words'
import './Lesson.css'

// 教學第一段：玩家親手按住互動鍵，在玻璃上開應用、回主頁、去儀表板，
// 最後放手。每一步真的做到才前進；中途放手，橫幅改為提醒再按住。
// 文字全部來自語言檔，本檔只負責步驟判定與橫幅／光暈同步。

type Step = 'hold' | 'open' | 'home' | 'dashboard' | 'letGo' | 'done'

interface Situation {
  held: boolean
  route: string
}

/** 每一步的完成條件與下一站；done 之後不再前進。 */
const ADVANCE: Partial<Record<Step, { when(s: Situation): boolean; to: Step }>> = {
  hold: { when: (s) => s.held, to: 'open' },
  open: { when: (s) => s.held && s.route.startsWith('app:'), to: 'home' },
  home: { when: (s) => s.route === 'home', to: 'dashboard' },
  dashboard: { when: (s) => s.route === 'dashboard', to: 'letGo' },
  letGo: { when: (s) => !s.held, to: 'done' },
}

/** 中途放手時要提醒再按住的步驟（hold 本身與完成後不提醒）。 */
const NEEDS_HOLD: ReadonlySet<Step> = new Set(['open', 'home', 'dashboard'])

/** 目前位置在玻璃上投下的光暈顏色；未知應用用音樂的光暈。 */
function glowFor(route: string): string {
  if (route === 'dashboard') return GLOW.dashboard
  if (!route.startsWith('app:')) return GLOW.home
  const app = route.slice('app:'.length)
  return app in GLOW ? GLOW[app as keyof typeof GLOW] : GLOW.music
}

export function Lesson({
  cw,
  interactionKey,
  held,
  route,
  next,
}: {
  cw: CompanionWords
  interactionKey: KeyCode
  held: boolean
  /** 駕駛室目前位置（home、dashboard、app:music 等），由主機回報。 */
  route: string
  next(): void
}) {
  const screen = useScreen()
  const words = useWords()
  const t = cw.tutorial
  const keyName = useKeyName(interactionKey, words)
  const fillKey = (text: string) => text.replaceAll('{key}', keyName)
  const [step, setStep] = useState<Step>('hold')

  // 條件一成立便即時前進（render 期間調整狀態，橫幅不落後一幀）；
  // 一次只走一步，與玩家實際操作同步。
  const advance = ADVANCE[step]
  if (advance?.when({ held, route })) setStep(advance.to)

  // 教學由主頁開始，只在進入時送一次。
  useEffect(() => {
    screen.go('home')
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  useEffect(() => {
    screen.glow(glowFor(route))
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [route])

  const letGoTooSoon = !held && NEEDS_HOLD.has(step)
  const banner = letGoTooSoon ? t.holdAgain : t[step].banner
  const bannerTitle = fillKey(banner.title)
  const bannerKey = `${bannerTitle}|${banner.text}`

  useEffect(() => {
    screen.banner({ title: bannerTitle, detail: banner.text })
    // 橫幅出現時玻璃上的圖示自動下移避讓（demo.css 的 data-yield）；
    // 每一步重送，令遲就緒的示範畫面也避讓，步驟之間不閃爍。
    screen.send({ type: 'yield', on: true })
    return () => screen.banner(null)
    // 以橫幅文字為鍵：文字不變便不重送。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [bannerKey])

  // 離開教學：圖示滑回原位。
  useEffect(
    () => () => screen.send({ type: 'yield', on: false }),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [],
  )

  const lesson = t[step]
  return (
    <Panel
      place="below"
      title={fillKey(lesson.title)}
      sub={fillKey(lesson.sub)}
      action={step === 'done' ? <Button onClick={next}>{t.next}</Button> : undefined}
    />
  )
}

// 玻璃的邏輯尺寸：點擊座標換算到這裡，駕駛室才對得準。
const GLASS = { width: 1280, height: 720 } as const

/**
 * 按住互動鍵期間覆蓋玻璃的觸控層：滑鼠即游標，逐點跟隨不做平滑；
 * 左鍵點擊換算成玻璃座標送入駕駛室。鍵盤仍歸視窗，藉此知道何時放手。
 */
export function TouchLayer({ active, press }: { active: boolean; press(at: { x: number; y: number }): void }) {
  const cursor = useRef<HTMLDivElement>(null)

  const glassPoint = (event: PointerEvent<HTMLDivElement>) => {
    const box = event.currentTarget.getBoundingClientRect()
    return {
      x: ((event.clientX - box.left) / box.width) * GLASS.width,
      y: ((event.clientY - box.top) / box.height) * GLASS.height,
    }
  }

  const moveCursor = (event: PointerEvent<HTMLDivElement>) => {
    const element = cursor.current
    if (!element) return
    const { x, y } = glassPoint(event)
    element.style.transform = `translate(${x}px, ${y}px)`
    element.dataset.visible = ''
  }

  const setPressing = (on: boolean) => {
    if (on) cursor.current?.setAttribute('data-pressing', '')
    else cursor.current?.removeAttribute('data-pressing')
  }

  const hideCursor = () => cursor.current?.removeAttribute('data-visible')

  useEffect(() => {
    if (!active) hideCursor()
  }, [active])

  return (
    <div
      className="ts-touch"
      data-active={active || undefined}
      onPointerMove={(event) => active && moveCursor(event)}
      onPointerLeave={hideCursor}
      onPointerDown={(event) => {
        if (!active || event.button !== 0) return
        event.preventDefault()
        moveCursor(event)
        setPressing(true)
        press(glassPoint(event))
      }}
      onPointerUp={() => setPressing(false)}
    >
      <div ref={cursor} className="ts-cursor" data-live>
        <i />
      </div>
    </div>
  )
}
