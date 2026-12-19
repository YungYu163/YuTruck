// YestPlay preview controller, written for YestPlay.
//
// Owns the iframe that shows the cabin page in demo mode, sends it
// commands, tracks the route it reports, and answers position queries
// for the onboarding cursor. While the companion window is not in
// front, both the room and the preview hold their animations still.

import { type RefObject, useCallback, useEffect, useRef, useState } from 'react'
import { DEMO_CHANNEL, type DemoCommand, type DemoReport } from '../../cabin/demo'
import { call, windowInFront } from '../bridge'

export interface Rect {
  x: number
  y: number
  width: number
  height: number
}

export function useDemo(): {
  frame: RefObject<HTMLIFrameElement | null>
  ready: boolean
  route: string
  send(command: DemoCommand): void
  locate(target: string): Promise<Rect | null>
} {
  const frame = useRef<HTMLIFrameElement>(null)
  const [ready, setReady] = useState(false)
  const [route, setRoute] = useState('home')
  const pending = useRef(new Map<number, (rect: Rect | null) => void>())
  const sequence = useRef(1)

  const send = useCallback((command: DemoCommand) => {
    frame.current?.contentWindow?.postMessage(
      { channel: DEMO_CHANNEL, ...command },
      location.origin,
    )
  }, [])

  useEffect(() => {
    const onMessage = (event: MessageEvent) => {
      if (event.origin !== location.origin) return
      if (event.source !== frame.current?.contentWindow) return
      const data = event.data as ({ channel?: string } & DemoReport) | null
      if (data?.channel !== DEMO_CHANNEL) return
      if (data.type === 'ready') setReady(true)
      else if (data.type === 'route') setRoute(data.route)
      else if (data.type === 'located') {
        pending.current.get(data.id)?.(data.rect)
        pending.current.delete(data.id)
      }
    }
    window.addEventListener('message', onMessage)
    return () => window.removeEventListener('message', onMessage)
  }, [])

  useEffect(() => {
    let alive = true
    let held: boolean | null = null
    let checking = false

    const refresh = () => {
      if (checking) return
      checking = true
      const visible = document.visibilityState === 'visible'
      windowInFront()
        .then((front) => {
          const away = !(visible && front)
          if (!alive || away === held) return
          held = away
          document.documentElement.toggleAttribute('data-away', away)
          send({ type: 'away', away })
          call('room_held', { held: away }).catch((error: unknown) =>
            console.error('Not logged', error),
          )
        }, console.error)
        .finally(() => {
          checking = false
        })
    }

    refresh()
    const timer = window.setInterval(refresh, 1000)
    window.addEventListener('focus', refresh)
    window.addEventListener('blur', refresh)
    document.addEventListener('visibilitychange', refresh)
    return () => {
      alive = false
      window.clearInterval(timer)
      window.removeEventListener('focus', refresh)
      window.removeEventListener('blur', refresh)
      document.removeEventListener('visibilitychange', refresh)
      document.documentElement.removeAttribute('data-away')
    }
  }, [send, ready])

  const locate = useCallback(
    (target: string) =>
      new Promise<Rect | null>((resolve) => {
        const id = sequence.current++
        pending.current.set(id, resolve)
        send({ type: 'locate', target, id })
        window.setTimeout(() => {
          if (pending.current.delete(id)) resolve(null)
        }, 1000)
      }),
    [send],
  )

  return { frame, ready, route, send, locate }
}
