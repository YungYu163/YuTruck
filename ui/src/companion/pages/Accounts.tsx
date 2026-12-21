import { useState } from 'react'
import type { Service } from '../accounts'
import type { Note, Words } from '../onboarding/words'
import { Panel } from '../room/parts'
import { banner, useSignOut, useWords } from '../room/room'
import { GLOW, useScreenAt } from '../room/screen'
import {
  type HostStatus,
  appleMusicSignIn,
  appleMusicSignOut,
  spotifySignIn,
  spotifySignOut,
  youtubeSignIn,
  youtubeSignOut,
} from '../useHostStatus'
import type { PageProps } from './page'
import './Accounts.css'

/**
 * YestPlay companion 重寫第五頁（第 2 批第一頁）：帳戶。
 *
 * 三項串流服務各一張卡，顯示登入狀態並提供登入／登出。
 * 行為與原頁逐項一致，不多不少：
 * - 次序 YouTube → Spotify → Apple Music；指標停在哪張卡，
 *   預覽房間的螢幕便亮起該服務的光暈（螢幕本身維持 Home，
 *   不在 companion 自己的 WebView 內載入服務的駕駛室 app，
 *   避免部分電腦的原生崩潰——原頁的防護原封保留）。
 * - 某項服務正在登入時，光暈與橫額改跟該服務，
 *   橫額提示玩家回到該服務的視窗完成登入。
 * - 狀態未查明（null）只顯示轉圈，不顯示文字、不給按鈕；
 *   已登入顯示「已登入」與登出按鈕，未登入顯示「尚未登入」
 *   與登入按鈕；登入進行中，狀態行改為回到視窗完成的提示。
 * - 登出沿用 useSignOut：按下即顯示忙碌並鎖住按鈕，
 *   直至服務回報已登出（或逾時可再試）；不新增自動登出，
 *   不加確認步驟、不改觸發時機，按鈕亦不放大到容易誤觸。
 * - 文案全用語言系統既有鍵（cw.accounts 標題與說明、
 *   onboarding words 的 accounts／spotify／appleMusic），
 *   43 種語言自動跟隨，本頁不新增任何文案。
 * accounts.ts 的狀態邏輯不動，本頁只做顯示與觸發。
 */

/** 一項服務在帳戶頁所需的全部資料：名稱、光暈、登入登出動作與其文案。 */
interface ServiceEntry {
  id: Service
  name: string
  mark: string
  glow: string
  signIn(): Promise<void>
  signOut(): Promise<void>
  /** 該服務此刻是否正在登入（由主機狀態回報）。 */
  signingIn(status: HostStatus | null): boolean
  /** 登入進行中的文案（YouTube 用帳戶自己的，其餘用各自的）。 */
  prompt(words: Words): { finishInWindow: string; signingIn: Note }
}

const SERVICES: ServiceEntry[] = [
  {
    id: 'youtube',
    name: 'YouTube',
    mark: 'Y',
    glow: GLOW.youtube,
    signIn: youtubeSignIn,
    signOut: youtubeSignOut,
    signingIn: (status) => status?.youtubeSigningIn ?? false,
    prompt: (words) => words.accounts,
  },
  {
    id: 'spotify',
    name: 'Spotify',
    mark: 'S',
    glow: GLOW.spotify,
    signIn: spotifySignIn,
    signOut: spotifySignOut,
    signingIn: (status) => status?.spotifySigningIn ?? false,
    prompt: (words) => words.spotify,
  },
  {
    id: 'appleMusic',
    name: 'Apple Music',
    mark: 'A',
    glow: GLOW.music,
    signIn: appleMusicSignIn,
    signOut: appleMusicSignOut,
    signingIn: (status) => status?.appleMusicSigningIn ?? false,
    prompt: (words) => words.appleMusic,
  },
]

export function Accounts({ status, cw, signedIn }: PageProps) {
  const words = useWords()
  const [pointed, setPointed] = useState<Service>('youtube')
  const busy = SERVICES.find((entry) => entry.signingIn(status)) ?? null
  const lit = busy ?? SERVICES.find((entry) => entry.id === pointed) ?? SERVICES[0]
  useScreenAt('home', lit.glow, busy ? banner(busy.prompt(words).signingIn, true) : null)

  return (
    <Panel place="page" title={cw.accounts.title} sub={cw.accounts.sub}>
      <div className="cp-accounts">
        {SERVICES.map((entry, index) => (
          <ServiceCard
            key={entry.id}
            entry={entry}
            status={status}
            known={signedIn[entry.id]}
            order={index}
            point={() => setPointed(entry.id)}
          />
        ))}
      </div>
    </Panel>
  )
}

/** 一項服務的卡：名稱、目前狀態，以及登入或登出按鈕（狀態未明時只有轉圈）。 */
function ServiceCard({
  entry,
  status,
  known,
  order,
  point,
}: {
  entry: ServiceEntry
  status: HostStatus | null
  known: boolean | null
  order: number
  point(): void
}) {
  const words = useWords()
  const w = words.accounts
  const checking = known === null
  const signedIn = known ?? false
  const signingIn = entry.signingIn(status)
  const signOut = useSignOut(signedIn, entry.signOut)

  const detail = checking
    ? null
    : signingIn
      ? entry.prompt(words).finishInWindow
      : signedIn
        ? w.signedIn
        : w.notSignedIn

  return (
    <section
      className="cp-accounts-card"
      data-state={checking ? 'checking' : signedIn ? 'in' : 'out'}
      style={{ animationDelay: `${order * 45}ms` }}
      onPointerEnter={point}
      onFocus={point}
      aria-label={entry.name}
    >
      <span className="cp-accounts-mark" aria-hidden="true">
        {entry.mark}
      </span>
      <span className="cp-accounts-text">
        <b>{entry.name}</b>
        {detail && (
          <span className="cp-accounts-detail" aria-live="polite">
            <i className="cp-accounts-dot" aria-hidden="true" />
            {detail}
          </span>
        )}
      </span>
      {checking ? (
        <span className="cp-accounts-spinner" aria-hidden="true" />
      ) : signedIn ? (
        <button
          type="button"
          className="cp-accounts-action cp-accounts-action-out"
          disabled={signOut.signingOut}
          onClick={signOut.start}
        >
          {signOut.signingOut && <span className="cp-accounts-spinner cp-accounts-spinner-small" aria-hidden="true" />}
          {w.signOut}
        </button>
      ) : (
        <button
          type="button"
          className="cp-accounts-action cp-accounts-action-in"
          disabled={signingIn}
          onClick={() => void entry.signIn()}
        >
          {signingIn && <span className="cp-accounts-spinner cp-accounts-spinner-small" aria-hidden="true" />}
          {w.signIn}
        </button>
      )}
    </section>
  )
}
