import type { PointerEvent, ReactNode } from 'react'
import { IN_APP } from './bridge'
import { shouldStartWindowDrag } from './windowDrag'

/**
 * YestPlay's own companion frame, drawn inside a transparent, undecorated Tauri window.
 *
 * The outer window carries a small transparent gutter for the shell's soft shadow; the shell
 * itself remains the established 900x600 companion surface, so page layout and the account/map
 * preview do not move. This is an original cold-chain frame: a quiet drag grip at the top and
 * two separate petrol-glass controls, rather than a copied native title bar.
 */
export function WindowChrome({ children }: { children: ReactNode }) {
  const drag = (event: PointerEvent<HTMLDivElement>) => {
    if (!IN_APP || !shouldStartWindowDrag(event.button, event.target)) return
    event.preventDefault()
    void import('@tauri-apps/api/window')
      .then(({ getCurrentWindow }) => getCurrentWindow().startDragging())
      .catch((error: unknown) => console.error('The companion window could not be dragged', error))
  }

  const act = (action: 'minimize' | 'close') => {
    if (!IN_APP) return
    void import('@tauri-apps/api/window')
      .then(({ getCurrentWindow }) => getCurrentWindow()[action]())
      .catch((error: unknown) => console.error(`The companion window could not ${action}`, error))
  }

  return (
    <div className="yp-window">
      <div className="yp-shell">
        {children}
        <div className="yp-drag" aria-hidden="true" onPointerDown={drag}>
          <i />
        </div>
        <div className="yp-window-controls">
          <button
            type="button"
            className="yp-window-button"
            aria-label="Minimize YestPlay"
            title="Minimize"
            onPointerDown={(event) => event.stopPropagation()}
            onClick={() => act('minimize')}
          >
            <svg viewBox="0 0 16 16" aria-hidden="true">
              <path d="M3.5 8.5h9" />
            </svg>
          </button>
          <button
            type="button"
            className="yp-window-button yp-window-close"
            aria-label="Close YestPlay"
            title="Close"
            onPointerDown={(event) => event.stopPropagation()}
            onClick={() => act('close')}
          >
            <svg viewBox="0 0 16 16" aria-hidden="true">
              <path d="m4 4 8 8M12 4l-8 8" />
            </svg>
          </button>
        </div>
      </div>
    </div>
  )
}
