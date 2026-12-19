import { Component, Fragment, type ErrorInfo, type ReactNode } from 'react'
import { recordDiagnosticError } from '../diagnostics'
import { Button, Note, Panel } from '../room/parts'

interface Props {
  title: string
  text: string
  retry: string
  children: ReactNode
}

interface State {
  error: Error | null
  /** Bumped to mount the page afresh. */
  attempt: number
  /** Automatic retries used since the last stable render (up to three, with backoff). */
  autoRetries: number
}

/**
 * Keeps one companion page's rendering failure from taking the whole window with it. The section list and the
 * truck screen stay up, the failed page is retried up to three times automatically with backoff (a transient bad state while a map is
 * being prepared, say), and after that the player can retry it by hand. This cannot catch a native WebView
 * renderer crash such as STATUS_BREAKPOINT; the map build's lower priority and reserved thread are what
 * reduce the pressure behind those.
 */
export class PageBoundary extends Component<Props, State> {
  state: State = { error: null, attempt: 0, autoRetries: 0 }
  private timer: ReturnType<typeof setTimeout> | null = null
  private stableTimer: ReturnType<typeof setTimeout> | null = null

  static getDerivedStateFromError(error: Error): Partial<State> {
    return { error }
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    recordDiagnosticError(error)
    console.error('companion: a page failed', error, info.componentStack)
    if (this.state.autoRetries >= 3 || this.timer !== null) return
    const delay = 1000 * 2 ** this.state.autoRetries
    this.timer = setTimeout(() => {
      this.timer = null
      this.setState(({ attempt, autoRetries }) => ({ error: null, attempt: attempt + 1, autoRetries: autoRetries + 1 }))
    }, delay)
  }

  componentDidUpdate(_props: Props, previous: State) {
    // After an automatic retry has rendered stably, a later unrelated failure gets its own retry.
    if (previous.error && !this.state.error && this.state.autoRetries > 0 && this.stableTimer === null) {
      this.stableTimer = setTimeout(() => {
        this.stableTimer = null
        if (!this.state.error) this.setState({ autoRetries: 0 })
      }, 5000)
    }
  }

  componentWillUnmount() {
    if (this.timer !== null) clearTimeout(this.timer)
    if (this.stableTimer !== null) clearTimeout(this.stableTimer)
  }

  private retry = () => {
    if (this.timer !== null) clearTimeout(this.timer)
    this.timer = null
    this.setState(({ attempt }) => ({ error: null, attempt: attempt + 1, autoRetries: 0 }))
  }

  render() {
    const { error, attempt } = this.state
    if (!error) return <Fragment key={attempt}>{this.props.children}</Fragment>
    return (
      <Panel
        place="page"
        title={this.props.title}
        sub={this.props.text}
        action={
          <Button glass onClick={this.retry}>
            {this.props.retry}
          </Button>
        }
      >
        <Note tone="bad">{error.message}</Note>
      </Panel>
    )
  }
}
