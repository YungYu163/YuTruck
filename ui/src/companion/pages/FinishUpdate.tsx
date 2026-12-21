import { useEffect, useRef, useState, type ReactNode } from 'react'
import { banner, explain, useGameRunning, useWords } from '../room/room'
import { useScreen } from '../room/screen'
import { type InstallReport, installIntoGame, type SetupState } from '../setup'
import type { CompanionWords } from './words'
import './FinishUpdate.css'

/**
 * YestPlay companion 重寫（第 5 批安裝組）：完成更新。
 * 查證不是死碼：更新通道雖已取消，玩家手動裝新版
 * setup.exe 後，遊戲內插件與 MOD 仍是舊版（setup 的
 * outdated），本組件在遊戲關閉後逐款自動裝入新版；
 * 需要管理員或被 Windows 拒絕時彈窗請玩家授權，
 * 可稍後再說（之後用安裝設定頁重新安裝）。
 * 行為與原組件逐項一致，安裝邏輯在 setup.ts，
 * 文案全用語言系統既有鍵，43 語言跟隨。
 */
export function FinishUpdate({ cw, setup }: { cw: CompanionWords; setup: SetupState }) {
  const w = cw.update.finish
  const words = useWords()
  const screen = useScreen()
  const running = useGameRunning()
  const [report, setReport] = useState<InstallReport | null>(null)
  const [working, setWorking] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [later, setLater] = useState(false)
  const tried = useRef(false)
  // 已完成的遊戲（以資料夾分辨）：逐款輪流。
  const [finished, setFinished] = useState<string[]>([])
  const game = setup.outdated.find((each) => !finished.includes(each.dir)) ?? null
  const done = report?.done ?? false

  const finish = async (administrator: boolean) => {
    if (!game) return
    setWorking(true)
    setError(null)
    try {
      const result = await installIntoGame(game.dir, administrator)
      setReport(result)
      if (result.done) {
        const left = setup.outdated.filter((each) => each.dir !== game.dir && !finished.includes(each.dir))
        setFinished([...finished, game.dir])
        // 下一款如本款一樣自動裝入。
        tried.current = false
        setReport(null)
        if (left.length === 0) {
          screen.reboot()
          screen.banner(banner(cw.update.banners.updated))
        }
      }
    } catch (e) {
      setError(explain(words, e))
    } finally {
      setWorking(false)
    }
  }

  // 遊戲關閉後自動裝入一次（裝入期間啟動遊戲則關閉後再試）。
  useEffect(() => {
    if (!game || running !== false || done) return
    if (tried.current && report?.plugin.state !== 'inUse') return
    tried.current = true
    void finish(false)
    // 每次遊戲關閉時。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [game?.dir, running])

  const plugin = report?.plugin
  const administrator = plugin?.state === 'needsAdministrator' || plugin?.state === 'declined'
  const asks = administrator || plugin?.state === 'failed'
  if (!game || done || later || !(asks || report?.modError || error)) return null
  return (
    <div className="cp-finishupdate-veil" onClick={working ? undefined : () => setLater(true)}>
      <section
        className="cp-finishupdate"
        role="dialog"
        aria-modal="true"
        aria-label={w.title}
        onClick={(event) => event.stopPropagation()}
      >
        <h2>{w.title}</h2>
        <p>{w.text}</p>
        {plugin?.state === 'declined' && (
          <Note>
            <b>{words.install.declined.title}</b> {words.install.declined.text}
          </Note>
        )}
        {plugin?.state === 'failed' && (
          <Note bad>
            <b>{words.install.pluginFailed}</b> {explain(words, plugin.error)}
          </Note>
        )}
        {report?.modError && (
          <Note bad>
            <b>{words.install.modFailed}</b> {explain(words, report.modError)}
          </Note>
        )}
        {error && <Note bad>{error}</Note>}
        {running && (
          <Note>
            <b>{cw.update.closeGame.title}</b> {cw.update.closeGame.text}
          </Note>
        )}
        <div className="cp-finishupdate-actions">
          <button type="button" className="cp-finishupdate-button" onClick={() => setLater(true)} disabled={working}>
            {cw.update.later}
          </button>
          <button
            type="button"
            className="cp-finishupdate-button"
            data-primary
            onClick={() => finish(administrator)}
            disabled={working || running !== false}
          >
            {working && <i className="cp-finishupdate-spinner" aria-hidden />}
            {w.button}
          </button>
        </div>
      </section>
    </div>
  )
}

function Note({ bad, children }: { bad?: boolean; children: ReactNode }) {
  return (
    <p className="cp-finishupdate-note" data-tone={bad ? 'bad' : undefined}>
      {children}
    </p>
  )
}
