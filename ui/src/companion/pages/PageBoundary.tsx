import { Component, Fragment, type ErrorInfo, type ReactNode } from 'react'
import { Panel } from '../room/parts'
import './PageBoundary.css'

interface Props {
  title: string
  text: string
  retry: string
  children: ReactNode
}

interface State {
  error: Error | null
  /** 每次重試遞增，令該頁重新掛載。 */
  attempt: number
  /** 本次失敗的一次自動重試是否已經用掉。 */
  autoRetried: boolean
}

const AUTO_RETRY_MS = 1000

function asError(value: unknown): Error {
  return value instanceof Error ? value : new Error(String(value))
}

/**
 * YestPlay companion 第 2 批第四頁：錯誤邊界。
 *
 * 一頁渲染失敗時，只隔離該頁，左欄與預覽螢幕繼續運作。
 * 行為與原邊界一致：失敗後一秒自動重試一次；若再失敗，
 * 顯示後備卡片與錯誤訊息，玩家可即時手動重試。手動重試後
 * 重新獲得一次自動重試機會。切換分區時 Companion 以 section
 * 作 key 重新掛載本邊界，因此錯誤狀態不會帶到下一頁。
 *
 * 文案由 Companion 傳入語言系統的 pageFailed 三鍵，
 * 43 種語言自動跟隨，本頁不新增任何文案。
 */
export class PageBoundary extends Component<Props, State> {
  state: State = { error: null, attempt: 0, autoRetried: false }
  private timer: ReturnType<typeof setTimeout> | null = null

  static getDerivedStateFromError(value: unknown): Partial<State> {
    return { error: asError(value) }
  }

  componentDidCatch(value: unknown, info: ErrorInfo) {
    console.error('companion: a page failed', value, info.componentStack)
    if (this.state.autoRetried || this.timer !== null) return
    this.timer = setTimeout(() => {
      this.timer = null
      this.setState(({ attempt }) => ({ error: null, attempt: attempt + 1, autoRetried: true }))
    }, AUTO_RETRY_MS)
  }

  componentWillUnmount() {
    this.clearTimer()
  }

  private clearTimer() {
    if (this.timer !== null) clearTimeout(this.timer)
    this.timer = null
  }

  private retry = () => {
    this.clearTimer()
    this.setState(({ attempt }) => ({ error: null, attempt: attempt + 1, autoRetried: false }))
  }

  render() {
    const { error, attempt } = this.state
    if (!error) return <Fragment key={attempt}>{this.props.children}</Fragment>

    return (
      <Panel place="page" title={this.props.title} sub={this.props.text}>
        <section className="cp-pageboundary" role="alert">
          <div className="cp-pageboundary-head">
            <span className="cp-pageboundary-badge" aria-hidden>
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.4" strokeLinecap="round">
                <path d="M12 5v9" />
                <path d="M12 18.5v.1" />
              </svg>
            </span>
            <p className="cp-pageboundary-message">{error.message}</p>
          </div>
          <button type="button" className="cp-pageboundary-retry" onClick={this.retry}>
            {this.props.retry}
          </button>
        </section>
      </Panel>
    )
  }
}
