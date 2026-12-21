import { useState } from 'react'
import { useWords } from '../room/room'
import { GLOW, ON_SCREEN, useScreen, useScreenAt, useTour } from '../room/screen'
import { finishSetup } from '../setup'
import type { CompanionWords, SectionId } from './words'
import './Tour.css'

/**
 * YestPlay companion 重寫第六頁（第 2 批第二頁）：導覽 Tour。
 *
 * 本檔有兩個匯出，介面與行為與原頁逐項一致，不多不少：
 *
 * TourCard——教學第二部分，逐個 companion 分區打開，
 * 左欄下方一張卡說明該分區的用途，按「下一步」前往下一分區，
 * 最後一張按「完成」結束導覽（次序與結束判定仍由 Companion
 * 的 nextInTour 決定，本卡只顯示與觸發 next）。
 *
 * Launch——教學結尾，預覽螢幕回到中央儀表板：三步說明
 * （開啟遊戲、坐上駕駛座、準備出發），游標示範按主畫面鍵
 * 進儀表板的節奏與光暈原封保留。按「完成設定」呼叫
 * finishSetup，成功才呼叫 done 進入 companion 並記錄教學完成，
 * 失敗把錯誤原文顯示在卡下、可再按一次重試——完成後不再
 * 重複彈出的判定不在本頁，本頁不新增任何完成標記寫入。
 *
 * 文案全用語言系統既有鍵（cw.sections、cw.tutorial.tour／
 * next／finish、onboarding words 的 launch），43 種語言自動
 * 跟隨，本頁不新增任何文案。不再借用 room 的 Panel／Button／
 * Note 元件，改自家卡片排版；不動開啟邏輯、不動其他頁面。
 */

/** 導覽卡：目前分區的名稱與用途說明，下一步／完成按鈕在右下。 */
export function TourCard({
  cw,
  section,
  last,
  next,
}: {
  cw: CompanionWords
  section: SectionId
  last: boolean
  next(): void
}) {
  return (
    <aside key={section} className="cp-tourcard" aria-live="polite">
      <b className="cp-tourcard-title">
        <i className="cp-tourcard-dot" aria-hidden="true" />
        <span>{cw.sections[section]}</span>
      </b>
      <p className="cp-tourcard-text">{cw.tutorial.tour[section]}</p>
      <div className="cp-tourcard-actions">
        <button type="button" className="cp-tourcard-next" onClick={next}>
          {last ? cw.tutorial.finish : cw.tutorial.next}
        </button>
      </div>
    </aside>
  )
}

/** 教學結尾：三步上路說明，完成設定按鈕與錯誤原文顯示。 */
export function Launch({ done }: { done(): void }) {
  const [error, setError] = useState<string | null>(null)
  const words = useWords()
  const screen = useScreen()
  useScreenAt('dashboard', GLOW.dashboard, null)
  useTour(
    [
      { tap: ON_SCREEN.homeButton, glow: GLOW.home, then: 3400 },
      { tap: ON_SCREEN.homeButton, glow: GLOW.dashboard, then: 4600 },
    ],
    2600,
  )

  const finish = () => {
    setError(null)
    finishSetup()
      .then(done)
      .catch((e: unknown) => setError(String(e)))
  }

  return (
    <section className="cp-tourlaunch" data-leaving={screen.leaving || undefined}>
      <h1 className="cp-tourlaunch-title">{words.launch.title}</h1>
      <ol className="cp-tourlaunch-steps">
        {words.launch.steps.map((step, at) => (
          <li key={at} className="cp-tourlaunch-step" style={{ animationDelay: `${at * 45}ms` }}>
            <b>
              <i aria-hidden="true">{new Intl.NumberFormat(words.locale).format(at + 1)}</i>
              <span>{step.title}</span>
            </b>
            <span className="cp-tourlaunch-step-text">{step.text}</span>
          </li>
        ))}
      </ol>
      {error && (
        <p className="cp-tourlaunch-error" role="alert">
          <i aria-hidden="true" />
          <span>{error}</span>
        </p>
      )}
      <div className="cp-tourlaunch-actions">
        <button type="button" className="cp-tourlaunch-done" onClick={finish}>
          {words.launch.done}
        </button>
      </div>
    </section>
  )
}
