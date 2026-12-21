import { useLayoutEffect, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import type { CompanionWords } from './words'
import './PrepareMapsSheet.css'

/**
 * YestPlay companion 重寫（第 4 批地圖組）：選擇重新準備的地圖。
 * 多於一張地圖時彈出，每張地圖列一次（共用玩家檔案合併），
 * 預設全選，玩家取消勾選不想重做的；全取消時開始按鈕停用。
 * 行為與原彈窗一致：點遮罩或取消關閉，點彈窗內不關閉，列表
 * 超出高度時底部淡出提示可捲動。文案用語言系統既有鍵。
 */
export interface MapChoice {
  folder: string
  title: string
  detail: string
}

export function PrepareMapsSheet({
  cw,
  maps,
  prepare,
  close,
}: {
  cw: CompanionWords
  maps: MapChoice[]
  prepare(folders: string[]): void
  close(): void
}) {
  const w = cw.map
  const [chosen, setChosen] = useState<ReadonlySet<string>>(() => new Set(maps.map((map) => map.folder)))
  const toggle = (folder: string) =>
    setChosen((before) => {
      const after = new Set(before)
      if (!after.delete(folder)) after.add(folder)
      return after
    })

  const listRef = useRef<HTMLDivElement>(null)
  const [moreBelow, setMoreBelow] = useState(false)
  useLayoutEffect(() => {
    const element = listRef.current
    if (!element) return
    const look = () => setMoreBelow(element.scrollHeight - element.scrollTop - element.clientHeight > 1)
    look()
    element.addEventListener('scroll', look)
    const observer = new ResizeObserver(look)
    observer.observe(element)
    return () => {
      element.removeEventListener('scroll', look)
      observer.disconnect()
    }
  }, [])

  const root = document.querySelector('.cp')
  if (!root) return null
  return createPortal(
    <div className="cp-preparemaps-veil" onClick={close}>
      <section
        className="cp-preparemaps"
        role="dialog"
        aria-modal="true"
        aria-label={w.prepareAgain}
        onClick={(event) => event.stopPropagation()}
      >
        <h2>{w.prepareAgain}</h2>
        <p>{w.pickText}</p>
        <div ref={listRef} className="cp-preparemaps-list" data-more={moreBelow || undefined}>
          {maps.map((map) => {
            const on = chosen.has(map.folder)
            return (
              <button
                key={map.folder}
                type="button"
                className="cp-preparemaps-row"
                data-chosen={on || undefined}
                aria-pressed={on}
                onClick={() => toggle(map.folder)}
              >
                <span className="cp-preparemaps-row-text">
                  <b title={map.title}>{map.title}</b>
                  <span>{map.detail}</span>
                </span>
                {on && (
                  <svg
                    className="cp-preparemaps-tick"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="2.6"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                    aria-hidden="true"
                  >
                    <path d="M5 12.5l4.5 4.5L19 7.5" />
                  </svg>
                )}
              </button>
            )
          })}
        </div>
        <div className="cp-preparemaps-actions">
          <button type="button" className="cp-preparemaps-cancel" onClick={close}>
            {cw.uninstall.cancel}
          </button>
          <button
            type="button"
            className="cp-preparemaps-go"
            disabled={chosen.size === 0}
            onClick={() => prepare(maps.filter((map) => chosen.has(map.folder)).map((map) => map.folder))}
          >
            {w.prepare}
          </button>
        </div>
      </section>
    </div>,
    root,
  )
}
