import { useEffect, useRef } from 'react'
import { bindable, buttonOf, isModifier, keyOf, useKeyName } from '../keys'
import type { Words } from '../onboarding/words'
import type { Binding, KeyCode } from '../useSettings'

/**
 * YestPlay companion 重寫（第 3 批第一組）：按鍵綁定按鈕。
 *
 * 按下按鈕後進入聆聽狀態，下一個按下的鍵（或滑鼠後退／前進
 * 側鍵）成為新綁定；聆聽期間同時按住操作螢幕鍵（with）時，
 * 綁定記為「配合操作鍵」。行為與原實現逐項一致：
 * - Esc、點按鈕以外位置、視窗失去焦點：取消，綁定不變；
 * - Shift／Ctrl／Alt 等修飾鍵在放開時才取用（若期間沒有其他
 *   鍵加入）；AltGr 同時送出 Ctrl 與右 Alt，取右 Alt；
 * - 操作螢幕鍵本身不被取作綁定，只記為配合狀態；聆聽開始前
 *   已按住的修飾型操作鍵，靠事件的 shift/ctrl/alt 旗標辨認；
 * - 不可綁定的鍵忽略，繼續聆聽；滑鼠側鍵阻止瀏覽器導覽。
 * 樣式用 Controls.css 的 .cp-controls-key（本頁獨有前綴），
 * 聆聽中琥珀脈動提示目前狀態，冰青只表示可按。
 */
export function KeyButton({
  binding,
  with: interactionKey,
  label,
  listening,
  listen,
  choose,
  words,
  pressKey,
}: {
  binding: Binding
  /** 操作螢幕鍵；綁定操作鍵本身時為 undefined。 */
  with?: KeyCode
  label: string
  listening: boolean
  /** 開始或停止聆聽（同一時間只聆聽一項綁定）。 */
  listen(on: boolean): void
  choose(binding: Binding): void
  words: Words
  /** 「請按下一個按鍵…」 */
  pressKey: string
}) {
  const button = useRef<HTMLButtonElement>(null)

  useEffect(() => {
    if (!listening) return
    // 操作鍵此刻是否按住；以及最後按下的修飾鍵（放開時取用）。
    let interactionHeld = false
    let pendingModifier: KeyCode | null = null

    const accept = (key: KeyCode, event?: KeyboardEvent) => {
      if (key === interactionKey || !bindable(key)) return
      const combined =
        interactionHeld ||
        (event !== undefined && interactionKey !== undefined && modifierFlagDown(event, interactionKey))
      choose({ key, withInteractionKey: interactionKey !== undefined && combined })
      listen(false)
    }

    const onKeyDown = (event: KeyboardEvent) => {
      event.preventDefault()
      event.stopPropagation()
      if (event.repeat) return
      if (event.key === 'Escape') {
        listen(false)
        return
      }
      const key = keyOf(event)
      if (key === null) return
      if (key === interactionKey) interactionHeld = true
      else if (isModifier(key)) pendingModifier = key
      else accept(key, event)
    }

    const onKeyUp = (event: KeyboardEvent) => {
      event.preventDefault()
      const key = keyOf(event)
      if (key === interactionKey) interactionHeld = false
      else if (key !== null && key === pendingModifier) accept(key)
    }

    const onMouseDown = (event: MouseEvent) => {
      const key = buttonOf(event.button)
      if (key === null) return
      if (key === interactionKey) {
        event.preventDefault()
        interactionHeld = true
        return
      }
      if (key === 0x05 || key === 0x06) {
        // 滑鼠後退／前進側鍵可作綁定。
        event.preventDefault()
        accept(key)
      } else if (!button.current?.contains(event.target as Node)) {
        // 點其他位置取消聆聽（點按鈕本身由其 onClick 處理）。
        listen(false)
      }
    }

    const onMouseUp = (event: MouseEvent) => {
      const key = buttonOf(event.button)
      if (key === interactionKey) interactionHeld = false
      if (key === 0x05 || key === 0x06) event.preventDefault()
    }

    const cancel = () => listen(false)

    const listeners: [string, EventListener, boolean][] = [
      ['keydown', onKeyDown as EventListener, true],
      ['keyup', onKeyUp as EventListener, true],
      ['mousedown', onMouseDown as EventListener, true],
      ['mouseup', onMouseUp as EventListener, true],
      ['auxclick', ((event: MouseEvent) => event.preventDefault()) as EventListener, true],
      ['blur', cancel, false],
    ]
    for (const [name, handler, capture] of listeners) window.addEventListener(name, handler, capture)
    return () => {
      for (const [name, handler, capture] of listeners) window.removeEventListener(name, handler, capture)
    }
  }, [listening, interactionKey, choose, listen])

  return (
    <button
      ref={button}
      type="button"
      className="cp-controls-key"
      data-listening={listening || undefined}
      aria-label={label}
      aria-pressed={listening}
      onClick={() => listen(!listening)}
    >
      {listening ? pressKey : <BindingName binding={binding} with={interactionKey} words={words} />}
    </button>
  )
}

/**
 * 事件旗標是否顯示操作鍵已按下（只適用 Shift／Ctrl／Alt 兩側）：
 * 用於聆聽開始前已按住操作鍵的情況。AltGr 同時帶 Ctrl 與 Alt，
 * 故左 Alt 要求 altKey 且非 ctrlKey。
 */
function modifierFlagDown(event: KeyboardEvent, key: KeyCode): boolean {
  switch (key) {
    case 0xa0:
    case 0xa1:
      return event.shiftKey
    case 0xa2:
    case 0xa3:
      return event.ctrlKey
    case 0xa4:
      return event.altKey && !event.ctrlKey
    case 0xa5:
      return event.altKey
    default:
      return false
  }
}

/** 綁定的顯示名稱：「左邊 Alt 鍵 + 1」，或單鍵如「F9」。 */
export function BindingName({
  binding,
  with: interactionKey,
  words,
}: {
  binding: Binding
  with?: KeyCode
  words: Words
}) {
  const key = useKeyName(binding.key, words)
  const screenKey = useKeyName(interactionKey ?? binding.key, words)
  return <>{interactionKey !== undefined && binding.withInteractionKey ? `${screenKey} + ${key}` : key}</>
}
