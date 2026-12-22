import { Component, type ErrorInfo, type ReactNode } from 'react'

/**
 * 駕駛室畫面出錯後暫時退場的等待時間（毫秒）：首次失敗等這麼久，其後每次接連失敗
 * 等待時間倍增，但不超過上限。
 */
const FIRST_RETRY_MS = 1000
const LONGEST_RETRY_MS = 30_000
/** 連續正常運行達此長度（毫秒）即視為已復原：下一次失敗重新由首次等待時間起算。 */
const RECOVERED_MS = 60_000

interface RecoveryState {
  failed: boolean
  /** 每次重試遞增，令駕駛室重新掛載。 */
  attempt: number
}

/** 第 `failures` 次接連失敗（由 0 起算）之後、重試之前應等待的毫秒數。 */
function retryDelayMs(failures: number): number {
  return Math.min(LONGEST_RETRY_MS, FIRST_RETRY_MS * 2 ** failures)
}

/**
 * 避免單一畫面出錯令貨車螢幕從此空白：駕駛室渲染拋出錯誤時，先短暫不顯示任何內容
 * （頁面本身透明，遊戲自身的畫面會透出來），然後把駕駛室重新掛載——各畫面自身的
 * 狀態重新開始，主機送來的資料則保留在 store 之中。若短時間內再次失敗，等待時間
 * 逐次拉長。
 */
export class Recovery extends Component<{ children: ReactNode }, RecoveryState> {
  state: RecoveryState = { failed: false, attempt: 0 }
  private consecutiveFailures = 0
  private lastFailureAt = 0
  private retryTimer: ReturnType<typeof setTimeout> | null = null

  static getDerivedStateFromError(): Partial<RecoveryState> {
    return { failed: true }
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    const now = performance.now()
    if (now - this.lastFailureAt > RECOVERED_MS) this.consecutiveFailures = 0
    this.lastFailureAt = now
    const wait = retryDelayMs(this.consecutiveFailures)
    this.consecutiveFailures += 1
    console.error(`cabin: a screen failed (retrying in ${wait} ms)`, error, info.componentStack)
    if (this.retryTimer !== null) clearTimeout(this.retryTimer)
    this.retryTimer = setTimeout(() => {
      this.retryTimer = null
      this.setState(({ attempt }) => ({ failed: false, attempt: attempt + 1 }))
    }, wait)
  }

  componentWillUnmount() {
    if (this.retryTimer !== null) clearTimeout(this.retryTimer)
  }

  render() {
    if (this.state.failed) return null
    return <FreshMount key={this.state.attempt}>{this.props.children}</FreshMount>
  }
}

/** 以 attempt 為 key 包住子內容，令每次重試都重新掛載。 */
function FreshMount({ children }: { children: ReactNode }) {
  return children
}
