import { openSupportPage } from '../useHostStatus'
import { Button, Panel } from '../room/parts'
import { GLOW, useScreenAt } from '../room/screen'
import type { PageProps } from './page'
import './Support.css'

/**
 * YestPlay companion 重寫第二頁：支持 YestPlay。
 * 按鈕經 host 開啟支援頁（網址由 host 設定，未設定時不開啟任何頁面）；
 * 頁面另加地區支援政策說明，讓玩家一眼看清支援範圍。
 * 預覽房間螢幕維持 Home，與原頁一致。
 */
export function Support({ cw }: PageProps) {
  const w = cw.support
  useScreenAt('home', GLOW.home, null)

  return (
    <Panel
      place="page"
      title={w.title}
      sub={w.sub}
      action={
        <Button glass onClick={() => void openSupportPage()}>
          {w.button}
        </Button>
      }
    >
      <div className="cp-support">
        <section className="cp-support-card cp-support-policy" aria-label={w.policy.title}>
          <h2>{w.policy.title}</h2>
          <p>{w.policy.text}</p>
        </section>
        <p className="cp-support-note">{w.note}</p>
      </div>
    </Panel>
  )
}
