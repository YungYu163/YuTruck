import { useEffect, useMemo, useState } from 'react'
import { useShallow } from 'zustand/react/shallow'
import { formatTripDistance } from '../../shared/format'
import { useLive } from '../state/store'
import { type Strings, useText } from '../state/text'
import { guidanceOf, type Maneuver, NOW_WITHIN, shownTurn, type Step } from './guidance'
import { ManeuverGlyph } from './ManeuverGlyph'

/** 步驟比較鍵: the maneuver itself (the route's own object, the same from one
 * read to the next) or `'arrive'`. */
type StepRef = Maneuver | 'arrive'

function refOf(step: Step | null): StepRef | null {
  return step && (step.kind === 'arrive' ? 'arrive' : step.maneuver)
}

function stepOf(ref: StepRef): Step {
  return ref === 'arrive' ? { kind: 'arrive' } : { kind: 'turn', maneuver: ref }
}

/** 下一步顯示資料: what, how far (already worded, so the card redraws only when the words
 * change), and what follows right after. `step` is `null` without a route. Read as values that stay the
 * same while nothing changes (a new object on every read would redraw the card forever). */
/** 路口卡顯示距離：接近路口 500 米內才出現，遠距離只留左上轉向卡，避免重複。 */
const JUNCTION_WITHIN = 500

function useGuidance(): { step: Step | null; distance: string; then: Step | null; nearJunction: boolean } {
  const text = useText()
  const { step, distance, then, nearJunction } = useLive(
    useShallow((state) => {
      const { route, routeNext, telemetry } = state
      const guidance = route
        ? guidanceOf(route.distances, route.maneuvers, routeNext, telemetry?.navigationDistance ?? 0)
        : null
      if (!guidance) return { step: null, distance: '', then: null, nearJunction: false }
      const distance =
        guidance.distance < NOW_WITHIN ? text.now : formatTripDistance(guidance.distance, text.decimal, state.mph)
      return {
        step: refOf(guidance.step),
        distance,
        then: refOf(guidance.then),
        nearJunction: guidance.distance <= JUNCTION_WITHIN,
      }
    }),
  )
  return useMemo(
    () => ({ step: step && stepOf(step), distance, then: then && stepOf(then), nearJunction }),
    [step, distance, then, nearJunction],
  )
}

/** 步驟文案: "Turn right", "At the roundabout, take the second exit". */
function instructionFor(step: Step, text: Strings): string {
  if (step.kind === 'arrive') return text.arrive
  // 經圓環折返顯示掉頭文案（shownTurn），不說「圓環走第 N 個出口」。
  const turn = shownTurn(step.maneuver)
  return turn === 'roundabout' ? text.roundabout(step.maneuver.exit ?? 1) : text.turns[turn]
}

/** 轉場時間, the card's coming and the "then" row's opening take, ms (the spring the UI
 * opens apps with: `--motion-spring-duration`, shell/transitions.css), and its going. */
const STEP_CHANGE_MS = 560
const CLOSE_MS = 320

/** 顯示中步驟: what, how far, and the step after it. */
interface Shown {
  key: string
  step: Step
  distance: string
  then: Step | null
  nearJunction: boolean
}

function keyOf(step: Step): string {
  return step.kind === 'arrive' ? 'arrive' : `${step.maneuver.node}:${shownTurn(step.maneuver)}`
}

/**
 * 步驟切換狀態: the current one (its distance live), the one it replaced while
 * that slides away, and whether the card is closing (the route ended: the last step stays while it goes).
 */
function useStepChange(current: Shown | null): { shown: Shown | null; leaving: Shown | null; closing: boolean } {
  const [shown, setShown] = useState(current)
  const [leaving, setLeaving] = useState<Shown | null>(null)
  // Adjusted while rendering (React's way for state that follows a prop): no frame shows the old state.
  if (current && current !== shown) {
    if (shown && shown.key !== current.key) setLeaving(shown)
    setShown(current)
  }
  const closing = current === null && shown !== null
  useEffect(() => {
    if (!leaving) return
    const timer = setTimeout(() => setLeaving(null), STEP_CHANGE_MS)
    return () => clearTimeout(timer)
  }, [leaving])
  useEffect(() => {
    if (!closing) return
    const timer = setTimeout(() => {
      setShown(null)
      setLeaving(null)
    }, CLOSE_MS)
    return () => clearTimeout(timer)
  }, [closing])
  return { shown, leaving, closing }
}

/** 保留最後值供收起動畫 */
function useKept<T>(value: T | null): T | null {
  const [kept, setKept] = useState(value)
  if (value !== null && value !== kept) setKept(value)
  return value ?? kept
}

/**
 * 引導卡（高德＋Google 結合試作）：左上大轉向卡只留距離大字加方向指示，
 * 卡下不再加方向大格（Yu 樣式）；轉彎強調改由行車線上的白色粗箭頭承擔。右上路口示意放大只在接近路口
 * 500 米內出現（以真實轉向角度繪製示意，非假造車道數），遠距離只留左上
 * 轉向卡避免重複；儀表板小工具維持精簡。無路線不顯示。
 */
export function GuidanceCard({ variant }: { variant: 'widget' | 'banner' }) {
  const text = useText()
  const { step, distance, then, nearJunction } = useGuidance()
  const current = useMemo(
    () => (step ? { key: keyOf(step), step, distance, then, nearJunction } : null),
    [step, distance, then, nearJunction],
  )
  const { shown, leaving, closing } = useStepChange(current)
  const thenShown = useKept(shown?.then ?? null)
  const glyphSize = variant === 'widget' ? 62 : 84

  const card = shown && (
    <article
      className={`guidance guidance-${variant} yp-guidance ${variant === 'widget' ? 'glass lg-system widget' : 'glass'}${closing ? ' closing' : ''}`}
      aria-label={`${shown.distance} ${instructionFor(shown.step, text)}`}
    >
      <div className="guidance-steps">
        {leaving && (
          <div key={`out:${leaving.key}`} className="guidance-step leaving" aria-hidden>
            <StepLines shown={leaving} size={glyphSize} text={text} />
          </div>
        )}
        <div key={shown.key} className={`guidance-step${leaving ? ' entering' : ''}`}>
          <StepLines shown={shown} size={glyphSize} text={text} />
        </div>
      </div>
      <div className={`guidance-then-slot${shown.then && !closing ? ' open' : ''}`}>
        <div className="guidance-then-clip">
          <div className="guidance-then">
            <span>{text.then}</span>
            {thenShown && <ManeuverGlyph step={thenShown} size={30} />}
            {thenShown && <span>{instructionFor(thenShown, text)}</span>}
          </div>
        </div>
      </div>
    </article>
  )
  if (variant === 'widget') {
    return <div className={`widget-slot${shown && !closing ? ' open' : ''}`}>{card}</div>
  }
  return (
    <>
      {card}
      {shown && !closing && shown.nearJunction && shown.step.kind === 'turn' && (
        <div className="yp-junction glass" aria-hidden>
          <span className="yp-junction-distance">{shown.distance}</span>
          <ManeuverGlyph step={shown.step} size={110} />
        </div>
      )}
    </>
  )
}

function StepLines({ shown, size, text }: { shown: Shown; size: number; text: Strings }) {
  return (
    <>
      <span className="yp-guidance-arrow">
        <ManeuverGlyph step={shown.step} size={size} />
      </span>
      <div className="yp-guidance-words">
        <div className="guidance-distance">{shown.distance}</div>
        <div className="guidance-instruction">{instructionFor(shown.step, text)}</div>
      </div>
    </>
  )
}
