import type { CompanionWords } from './words'
import './GameStoppedSheet.css'

/**
 * YestPlay companion 重寫第四頁：地圖準備已停止。
 *
 * 玩家在地圖準備期間啟動遊戲，準備便會停下來；這個彈窗蓋在
 * 新手引導或主畫面之上，講清發生了甚麼、關閉遊戲後會重新開始、
 * 要等地圖準備好才玩。行為與原版一致：只有按「好」才關閉，
 * 點外圍或按 Esc 都不會關，避免玩家未看清便誤關。
 * 文案沿用語言系統的 map.gameStopped，43 種語言自動跟隨。
 */
export function GameStoppedSheet({ cw, close }: { cw: CompanionWords; close(): void }) {
  const w = cw.map.gameStopped
  return (
    <div className="cp-gamestopped-veil">
      <section
        className="cp-gamestopped"
        role="alertdialog"
        aria-modal="true"
        aria-label={w.title}
        aria-describedby="cp-gamestopped-text"
      >
        <div className="cp-gamestopped-head">
          <span className="cp-gamestopped-badge" aria-hidden="true">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.4" strokeLinecap="round">
              <path d="M9 5v14" />
              <path d="M15 5v14" />
            </svg>
          </span>
          <h2>{w.title}</h2>
        </div>
        <p id="cp-gamestopped-text" className="cp-gamestopped-text">
          {w.text}
        </p>
        <div className="cp-gamestopped-actions">
          <button type="button" className="cp-gamestopped-ok" autoFocus onClick={close}>
            {w.ok}
          </button>
        </div>
      </section>
    </div>
  )
}
