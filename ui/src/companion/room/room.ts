// YestPlay 房間共用邏輯：語言環境、標題拆字、遊戲與登入狀態、
// 地圖建立進度的平滑顯示，以及遊戲摘要與錯誤說明。

import { createContext, type CSSProperties, useContext, useEffect, useState } from 'react'
import { count, fill, type Words, wordsFor } from '../onboarding/words'
import { type GameInfo, gameRunning } from '../setup'
import { startedOver } from '../mapRound'
import type { MapStage } from '../useHostStatus'
import type { Banner } from './TruckScreen'

/** 房間文字所用的語言，以及「返回」按鈕的名稱。 */
export const RoomText = createContext<{ locale: string; back: string }>({
  locale: 'en-US',
  back: 'Back',
})

/** 把進場次序寫成 CSS 變數，讓樣式按次序安排動畫延遲。 */
export const n = (place: number) => ({ '--n': place }) as CSSProperties

// 判斷一段文字是否含有字母或數字（標點與空白不算）。
const HAS_WORD_CHARACTER = /\p{L}|\p{N}/u

/** 把文字拆成使用者眼中的「字」：連同附加符號的一個字母算一字。 */
function graphemesOf(text: string, locale: string): string[] {
  const segmenter = new Intl.Segmenter(locale, { granularity: 'grapheme' })
  return Array.from(segmenter.segment(text), (part) => part.segment)
}

/**
 * 標題拆解：按語言的斷詞規則切成詞組，每組附上逐字陣列，
 * 以及該組第一個字在整句中的位置。
 * 沒有字母／數字的片段（空白、標點）併入前一組，避免一行以標點開頭；
 * 中文、日文沒有空格，則按可斷行位置切分。
 */
export function headline(title: string, locale: string): { letters: string[]; start: number }[] {
  const groups: { letters: string[]; start: number }[] = []
  let consumed = 0

  const wordSegmenter = new Intl.Segmenter(locale, { granularity: 'word' })
  for (const { segment } of wordSegmenter.segment(title)) {
    const letters = graphemesOf(segment, locale)
    const previous = groups[groups.length - 1]
    if (previous && !HAS_WORD_CHARACTER.test(segment)) {
      previous.letters.push(...letters)
    } else {
      groups.push({ letters, start: consumed })
    }
    consumed += letters.length
  }
  return groups
}

/** 把一則提示的標題與內文組成螢幕橫幅。 */
export function banner(note: { title: string; text: string }, busy = false): Banner {
  return { title: note.title, detail: note.text, busy }
}

/**
 * 遊戲是否正在運行：掛載時先查一次，之後每兩秒再查。
 * 上一次查詢未回來時不重複發出；查不到（出錯）時回報 null。
 */
export function useGameRunning(): boolean | null {
  const [running, setRunning] = useState<boolean | null>(null)

  useEffect(() => {
    let mounted = true
    let queryInFlight = false

    const poll = () => {
      if (queryInFlight) return
      queryInFlight = true
      gameRunning()
        .then((now) => {
          if (mounted) setRunning(now)
        })
        .catch(() => {
          if (mounted) setRunning(null)
        })
        .finally(() => {
          queryInFlight = false
        })
    }

    poll()
    const timer = window.setInterval(poll, 2000)
    return () => {
      mounted = false
      window.clearInterval(timer)
    }
  }, [])

  return running
}

/** 登出最長等待時間（毫秒）：逾時或失敗後，按鈕可再次按下。 */
export const SIGN_OUT_WAIT = 20000

/**
 * 登出進行中的狀態。登出需時（服務頁面要重新載入），期間按鈕顯示忙碌且不可重按；
 * 服務確認已登出、登出出錯，或等滿 SIGN_OUT_WAIT 後，狀態解除。
 */
export function useSignOut(signedIn: boolean, signOut: () => Promise<void>): { signingOut: boolean; start(): void } {
  const [signingOut, setSigningOut] = useState(false)

  // 已確認登出：立即解除忙碌狀態（渲染期間調整，React 會即時重渲染）。
  if (signingOut && !signedIn) setSigningOut(false)

  useEffect(() => {
    if (!signingOut) return
    const timer = window.setTimeout(() => setSigningOut(false), SIGN_OUT_WAIT)
    return () => window.clearTimeout(timer)
  }, [signingOut])

  const start = () => {
    setSigningOut(true)
    signOut().catch(() => setSigningOut(false))
  }

  return { signingOut, start }
}

/** 登入狀態最長等待時間（毫秒）：逾時當作未登入，不讓玩家一直等。 */
export const CHECK_WAIT = 15000

/**
 * 登入步驟是否仍在確認狀態：顯示時只查一次（check 在背景執行服務），
 * 狀態已知、查詢出錯，或等滿 CHECK_WAIT 後，便不再等待。
 */
export function useChecking(known: boolean, check: () => Promise<void>): boolean {
  const [gaveUpWaiting, setGaveUpWaiting] = useState(false)

  useEffect(() => {
    check().catch(() => setGaveUpWaiting(true))
    const timer = window.setTimeout(() => setGaveUpWaiting(true), CHECK_WAIT)
    return () => window.clearTimeout(timer)
    // 只在步驟首次顯示時查詢一次。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  return !known && !gaveUpWaiting
}

/** 引導流程的文字，以及該語言的遊戲代碼（例如 tr_tr）。 */
export const WordsContext = createContext<{ words: Words; code: string }>({
  words: wordsFor('en_us'),
  code: 'en_us',
})

export function useWords(): Words {
  return useContext(WordsContext).words
}

// 顯示進度最多可滑行到建立程式回報值前方多少（0 至 1 的比例）。
const GLIDE_AHEAD = 0.03

/**
 * 把建立程式回報的進度整理成合理的比例：
 * 非有限值或 null 一律當作未知，超出範圍則夾回 0 至 1，
 * 免得進度條與百分比變成 NaN 或倒退。
 */
export function clampProgress(done: number | null): number | null {
  if (done === null || !Number.isFinite(done)) return null
  return Math.min(1, Math.max(0, done))
}

/**
 * 滑行的終點：領先回報值一點，但永遠不落後於回報值。
 * 若某階段的終點已被回報值越過，也不能把顯示進度逐格往回拖。
 */
export function glideCeiling(done: number, ends: number): number {
  const aheadByFixedStep = done + GLIDE_AHEAD
  const aheadByRemainingShare = done + (ends - done) * 0.94
  return Math.max(done, Math.min(aheadByFixedStep, aheadByRemainingShare))
}

/**
 * 地圖建立各階段的終點比例與約需秒數。
 * 終點按建立程式分配工作量的方式劃分；秒數為基本地圖、一般效能下的實測約數。
 */
export const MAP_STAGES: { stage: MapStage; ends: number; seconds: number }[] = [
  { stage: 'reading', ends: 0.03, seconds: 12 },
  { stage: 'drawing', ends: 0.881, seconds: 290 },
  { stage: 'tiles', ends: 0.996, seconds: 40 },
  { stage: 'saving', ends: 1, seconds: 1 },
]

/**
 * 供顯示的建立進度。建立程式只在階段起點回報，兩次回報之間，
 * 顯示值按該階段的預計耗時慢慢滑行，越接近終點越慢，
 * 但不會在建立程式之前抵達下一階段，也不會領先回報值太多。
 * build 標識正在顯示哪一次建立：換了另一次（地圖逐張建立），
 * 或回報值倒退（重新開始，見 startedOver），顯示值即由現值重新起步。
 */
export function useGlidingProgress(
  rawDone: number | null,
  stage: MapStage | null,
  build: string | null = null,
): number {
  const done = clampProgress(rawDone)
  const [shown, setShown] = useState(done ?? 0)
  const [trackedBuild, setTrackedBuild] = useState(build)
  const [previousDone, setPreviousDone] = useState(done)

  // 換了建立對象：顯示值重置到新對象的現值。
  if (build !== trackedBuild) {
    setTrackedBuild(build)
    setShown(done ?? 0)
  }
  // 回報值倒退代表重新開始：顯示值跟著回到現值，不停留在舊高位。
  if (done !== previousDone) {
    setPreviousDone(done)
    if (startedOver(previousDone, done)) setShown(done ?? 0)
  }

  useEffect(() => {
    if (done === null || stage === null) return
    const stageInfo = MAP_STAGES.find((known) => known.stage === stage) ?? MAP_STAGES[0]
    const ceiling = glideCeiling(done, stageInfo.ends)
    // 每 200 毫秒走完餘下距離的一部分，約在階段耗時內走完九成半。
    const stepRate = 1 - Math.exp(-0.2 / (stageInfo.seconds / 3))

    const timer = window.setInterval(() => {
      // 視窗隱藏時不用以每秒五格的速度重繪；下一次狀態回報會追上。
      if (document.hidden) return
      setShown((current) => {
        const base = Math.max(current, done)
        const next = base + (ceiling - base) * stepRate
        return ceiling - next < 0.0001 ? ceiling : next
      })
    }, 200)
    return () => window.clearInterval(timer)
  }, [done, stage])

  return Math.max(shown, done ?? 0)
}

/** 一行遊戲摘要：版本、尋獲方式與 DLC 數量。 */
export function gameSummary(words: Words, game: GameInfo): string {
  const { summary } = words
  const version = game.version ? fill(summary.version, { version: game.version }) : summary.versionUnknown
  const parts = [version, summary[game.foundBy], count(words, summary.dlcs, game.dlcs)]
  return parts.join(' · ')
}

/** 把安裝過程的錯誤翻成玩家語言；不認識的錯誤原樣顯示。 */
export function explain(words: Words, error: unknown): string {
  const text = String(error)
  const knownErrors: Record<string, string> = {
    notTheGame: words.game.notTheGame,
    gameGone: words.game.gameGone,
    noPlugin: words.install.noPlugin,
    noDocuments: words.install.noDocuments,
  }
  return knownErrors[text] ?? text
}
