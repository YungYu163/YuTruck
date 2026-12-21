import type { PointerEvent, ReactNode } from 'react'
import { IN_APP } from './bridge'
import { shouldStartWindowDrag } from './windowDrag'

/**
 * YestPlay 自家視窗框（第 7 批收尾，獨立重寫）。
 * 透明無邊框 Tauri 視窗內繪製 900×600 深 petrol 外殼，
 * 頂部拖拽握把與最小化／關閉兩枚控制鈕。
 * 拖拽、最小化、關閉行為與原版一致；預覽環境不動作。
 * 美感分工：冰青只表示可按，關閉鈕 hover 才轉紅表示危險
 * （樣式在 companion.css 視窗框段，本檔不改 class）。
 */
type WindowAction = 'minimize' | 'close'

async function currentWindow() {
  const { getCurrentWindow } = await import('@tauri-apps/api/window')
  return getCurrentWindow()
}

export function WindowChrome({ children }: { children: ReactNode }) {
  const startDrag = (event: PointerEvent<HTMLDivElement>) => {
    if (!IN_APP || !shouldStartWindowDrag(event.button, event.target)) return
    event.preventDefault()
    currentWindow()
      .then((win) => win.startDragging())
      .catch((error: unknown) => console.error('The companion window could not be dragged', error))
  }

  const act = (action: WindowAction) => {
    if (!IN_APP) return
    currentWindow()
      .then((win) => win[action]())
      .catch((error: unknown) => console.error(`The companion window could not ${action}`, error))
  }

  const controls: Array<{ action: WindowAction; label: string; title: string; close?: boolean; path: string }> = [
    { action: 'minimize', label: 'Minimize YestPlay', title: 'Minimize', path: 'M3.5 8.5h9' },
    { action: 'close', label: 'Close YestPlay', title: 'Close', close: true, path: 'm4 4 8 8M12 4l-8 8' },
  ]

  return (
    <div className="yp-window">
      <div className="yp-shell">
        {children}
        <div className="yp-drag" aria-hidden="true" onPointerDown={startDrag}>
          <i />
        </div>
        <div className="yp-window-controls">
          {controls.map((control) => (
            <button
              key={control.action}
              type="button"
              className={control.close ? 'yp-window-button yp-window-close' : 'yp-window-button'}
              aria-label={control.label}
              title={control.title}
              onPointerDown={(event) => event.stopPropagation()}
              onClick={() => act(control.action)}
            >
              <svg viewBox="0 0 16 16" aria-hidden="true">
                <path d={control.path} />
              </svg>
            </button>
          ))}
        </div>
      </div>
    </div>
  )
}
