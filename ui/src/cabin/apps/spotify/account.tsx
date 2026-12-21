import { useState } from 'react'
import { useText } from '../../state/text'
import { PersonGlyph } from './glyphs'
import { Cover } from './parts'
import { logIn, logOut, signUp, useAccount, useSpotify } from './spotify'

/**
 * Spotify 帳戶相關畫面：頂列登入／註冊入口與帳戶選單、未登入時的
 * 預覽橫幅、以及嘗試播放或收藏時彈出的登入提示。
 *
 * 三件皆以帳戶狀態（unknown／out／in）分流：狀態未明時不搶先顯示
 * 任何入口，避免閃爍或誤導。class 名稱與語言鍵為既有契約，逐一保留；
 * 按鈕尺寸與深青底色由 spotify.css 統一控制，駕駛室內大字大按鈕。
 */

/* ---------- 頂列帳戶入口 ---------- */

/** 未登入：文字式「註冊」加白色膠囊「登入」，與頂列其他元素並排。 */
function SignedOutButtons() {
  const text = useText()
  return (
    <>
      <button type="button" className="sp-sign-up" onClick={signUp}>
        {text.spotify.signUp}
      </button>
      <button type="button" className="sp-pill white" onClick={logIn}>
        {text.spotify.logIn}
      </button>
    </>
  )
}

/** 已登入：圓形帳戶鈕，點按展開選單，選單內只有「登出」一項。 */
function AccountMenu() {
  const text = useText()
  const [menuOpen, setMenuOpen] = useState(false)

  const chooseLogOut = () => {
    setMenuOpen(false)
    logOut()
  }

  return (
    <div className="sp-account">
      <button
        type="button"
        className="sp-round sp-me"
        aria-label={text.spotify.account}
        aria-expanded={menuOpen}
        onClick={() => setMenuOpen(!menuOpen)}
      >
        <PersonGlyph />
      </button>
      {menuOpen && (
        <div className="sp-menu" role="menu">
          <button type="button" role="menuitem" onClick={chooseLogOut}>
            {text.spotify.logOut}
          </button>
        </div>
      )}
    </div>
  )
}

/**
 * 頂列末端帳戶區：播放器尚未回報登入狀態時整區留空；
 * 未登入顯示註冊／登入，已登入顯示帳戶選單鈕。
 */
export function AccountButtons() {
  const account = useAccount()
  if (account === 'unknown') return null
  return account === 'out' ? <SignedOutButtons /> : <AccountMenu />
}

/* ---------- 底部預覽橫幅 ---------- */

/**
 * 應用底部橫幅，佔據已登入時迷你播放器的位置。
 * 登入流程已在電腦端開啟時，優先提示用戶到電腦完成（不論帳戶狀態）；
 * 否則僅在未登入時顯示免費註冊邀請。aside 時以 away 類別滑走。
 */
export function PreviewBanner({ aside }: { aside: boolean }) {
  const text = useText()
  const account = useAccount()
  const signingIn = useSpotify((state) => state.signingIn)

  if (signingIn) {
    return (
      <p className={aside ? 'sp-banner sp-signing-in away' : 'sp-banner sp-signing-in'} role="status">
        <PersonGlyph />
        {text.spotify.finishOnPc}
      </p>
    )
  }
  if (account !== 'out') return null

  return (
    <div className={aside ? 'sp-banner away' : 'sp-banner'}>
      <span className="sp-banner-text">
        <b>{text.spotify.previewTitle}</b>
        <span>{text.spotify.previewText}</span>
      </span>
      <button type="button" className="sp-pill white" onClick={signUp}>
        {text.spotify.signUpFree}
      </button>
    </div>
  )
}

/* ---------- 登入提示彈窗 ---------- */

/**
 * 未登入時嘗試播放／收藏等操作觸發的提示彈窗：
 * 有封面時左圖右文，無封面時縮小為純文字卡。
 * 點按遮罩或「暫時不要」關閉；點按卡片本身不關閉。
 * 文案依觸發原因（prompt.reason）從語言檔取用。
 */
export function LogInPrompt() {
  const text = useText()
  const prompt = useSpotify((state) => state.prompt)
  if (!prompt) return null

  const words = text.spotify.prompts[prompt.reason]
  const dismiss = () => useSpotify.setState({ prompt: null })

  return (
    <div className="sp-prompt-veil" onClick={dismiss}>
      <div
        className={prompt.cover ? 'sp-prompt' : 'sp-prompt small'}
        role="dialog"
        aria-label={words.title}
        onClick={(event) => event.stopPropagation()}
      >
        {prompt.cover && <Cover item={prompt.cover} className="sp-prompt-cover" />}
        <div className="sp-prompt-text">
          <h2>{words.title}</h2>
          {words.text && <p>{words.text}</p>}
          <button type="button" className="sp-pill green" onClick={signUp}>
            {text.spotify.signUpFree}
          </button>
          <p className="sp-prompt-log-in">
            {text.spotify.haveAccount}{' '}
            <button type="button" onClick={logIn}>
              {text.spotify.logIn}
            </button>
          </p>
          <button type="button" className="sp-prompt-close" onClick={dismiss}>
            {text.spotify.notNow}
          </button>
        </div>
      </div>
    </div>
  )
}
