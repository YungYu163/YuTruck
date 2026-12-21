// YestPlay 預覽控制器。
//
// 管理顯示車機頁面（示範模式）的 iframe：向它發送指令、
// 追蹤它回報的所在頁面，並回答引導游標的位置查詢。
// 伴隨視窗不在前景時，房間與預覽一併暫停動畫。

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

  // 等待定位回覆的查詢：編號對應其 resolve 函數。
  const awaitingLocation = useRef(new Map<number, (rect: Rect | null) => void>())
  const nextQueryId = useRef(1)

  const send = useCallback((command: DemoCommand) => {
    frame.current?.contentWindow?.postMessage({ channel: DEMO_CHANNEL, ...command }, location.origin)
  }, [])

  // 接收預覽頁面的回報。來源、視窗與頻道三者都對上才受理，
  // 免得其他頁面或擴充功能的訊息混入。
  useEffect(() => {
    const handleReport = (event: MessageEvent) => {
      if (event.origin !== location.origin) return
      if (event.source !== frame.current?.contentWindow) return
      const report = event.data as ({ channel?: string } & DemoReport) | null
      if (report?.channel !== DEMO_CHANNEL) return

      switch (report.type) {
        case 'ready':
          setReady(true)
          break
        case 'route':
          setRoute(report.route)
          break
        case 'located': {
          const resolve = awaitingLocation.current.get(report.id)
          awaitingLocation.current.delete(report.id)
          resolve?.(report.rect)
          break
        }
      }
    }

    window.addEventListener('message', handleReport)
    return () => window.removeEventListener('message', handleReport)
  }, [])

  // 每秒（以及焦點／可見度變化時）確認使用者是否還在看：
  // 頁面可見且視窗在前景才算在場，否則通知房間與預覽暫停，
  // 並記錄 room_held。狀態未變時不重複通知。
  useEffect(() => {
    let mounted = true
    let heldState: boolean | null = null
    let checkingPresence = false

    const checkPresence = () => {
      if (checkingPresence) return
      checkingPresence = true
      const pageVisible = document.visibilityState === 'visible'
      windowInFront()
        .then((inFront) => {
          const away = !(pageVisible && inFront)
          if (!mounted || away === heldState) return
          heldState = away
          document.documentElement.toggleAttribute('data-away', away)
          send({ type: 'away', away })
          call('room_held', { held: away }).catch((error: unknown) => console.error('Not logged', error))
        }, console.error)
        .finally(() => {
          checkingPresence = false
        })
    }

    checkPresence()
    const timer = window.setInterval(checkPresence, 1000)
    window.addEventListener('focus', checkPresence)
    window.addEventListener('blur', checkPresence)
    document.addEventListener('visibilitychange', checkPresence)

    return () => {
      mounted = false
      window.clearInterval(timer)
      window.removeEventListener('focus', checkPresence)
      window.removeEventListener('blur', checkPresence)
      document.removeEventListener('visibilitychange', checkPresence)
      document.documentElement.removeAttribute('data-away')
    }
  }, [send, ready])

  // 查詢元素位置：一秒內沒有回覆便當作找不到。
  const locate = useCallback(
    (target: string) =>
      new Promise<Rect | null>((resolve) => {
        const id = nextQueryId.current++
        awaitingLocation.current.set(id, resolve)
        send({ type: 'locate', target, id })
        window.setTimeout(() => {
          if (awaitingLocation.current.delete(id)) resolve(null)
        }, 1000)
      }),
    [send],
  )

  return { frame, ready, route, send, locate }
}
