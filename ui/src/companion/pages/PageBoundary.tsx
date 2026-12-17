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
  /** The one automatic retry after a failure has been used. */
  autoRetried: boolean
}

/**
 * Keeps one companion page's rendering failure from taking the whole window with it. The section list and the
 * truck screen stay up, the failed page is retried once automatically (a transient bad state while a map is
 * being prepared, say), and after that the player can retry it by hand. This cannot catch a native WebView
 * renderer crash such as STATUS_BREAKPOINT; the map build's lower priority and reserved thread are what
 * reduce the pressure behind those.
 */
export class PageBoundary extends Component<Props, State> {
  state: State = { error: null, attempt: 0, autoRetried: false }
  private timer: ReturnType<typeof setTimeout> | null = null
  private stableTimer: ReturnType<typeof setTimeout> | null = null

  static getDerivedStateFromError(error: Error): Partial<State> {
    return { error }
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    recordDiagnosticError(error)
    console.error('companion: a page failed', error, info.componentStack)
    if (this.state.autoRetried || this.timer !== null) return
    this.timer = setTimeout(() => {
      this.timer = null
      this.setState(({ attempt }) => ({ error: null, attempt: attempt + 1, autoRetried: true }))
    }, 1000)
  }

  componentDidUpdate(_props: Props, previous: State) {
    // After an automatic retry has rendered stably, a later unrelated failure gets its own retry.
    if (previous.error && !this.state.error && this.state.autoRetried && this.stableTimer === null) {
      this.stableTimer = setTimeout(() => {
        this.stableTimer = null
        if (!this.state.error) this.setState({ autoRetried: false })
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
    this.setState(({ attempt }) => ({ error: null, attempt: attempt + 1, autoRetried: false }))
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
