import { useEffect, useState } from 'react'
import { buttonOf, keyOf } from '../keys'
import type { InteractionMode, KeyCode } from '../useSettings'

/**
 * YestPlay companion 重寫（第 3 批第一組）：玩家按鍵的按住狀態。
 *
 * 教學期間（active）追蹤玩家選定的按鍵（鍵盤鍵或滑鼠側鍵）：
 * - hold 模式：按下為 true、放開為 false；
 * - toggle 模式：每按一下切換開關，與遊戲內一致。
 * 行為與原實現逐項一致：按鍵自動重複只算一次按下；滑鼠側鍵
 * 阻止瀏覽器前進／後退；視窗失去焦點即回復未按住；停用或
 * 卸載時清除監聽並回復未按住，避免狀態卡住。
 */
export function useHeldKey(key: KeyCode, mode: InteractionMode, active: boolean): boolean {
  const [held, setHeld] = useState(false)

  useEffect(() => {
    if (!active) return

    const applyPress = (pressed: boolean) => {
      if (mode === 'hold') setHeld(pressed)
      else if (pressed) setHeld((on) => !on)
    }

    const keyboard = (pressed: boolean) => (event: KeyboardEvent) => {
      if (keyOf(event) !== key) return
      event.preventDefault()
      if (!event.repeat) applyPress(pressed)
    }

    // pressed 為 null 代表只攔截瀏覽器導覽（auxclick），不改變狀態。
    const mouse = (pressed: boolean | null) => (event: MouseEvent) => {
      if (buttonOf(event.button) !== key) return
      event.preventDefault()
      if (pressed !== null) applyPress(pressed)
    }

    const release = () => setHeld(false)

    const listeners: [string, EventListener][] = [
      ['keydown', keyboard(true) as EventListener],
      ['keyup', keyboard(false) as EventListener],
      ['mousedown', mouse(true) as EventListener],
      ['mouseup', mouse(false) as EventListener],
      ['auxclick', mouse(null) as EventListener],
      ['blur', release],
    ]
    for (const [name, handler] of listeners) window.addEventListener(name, handler)
    return () => {
      for (const [name, handler] of listeners) window.removeEventListener(name, handler)
      setHeld(false)
    }
  }, [key, mode, active])

  return held
}
