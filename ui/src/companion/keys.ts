import { useEffect, useState } from 'react'
import { call } from './bridge'
import type { Words } from './onboarding/words'
import { KEY_PRESETS, type KeyCode, type KeyPreset } from './useSettings'

// 按鍵編號一律用 Windows 虛擬鍵碼：遊戲插件在遊戲內檢查的正是這套編號，
// companion 的鍵盤／滑鼠事件也要換算成同一套，玩家選的鍵才對得上。

/**
 * 左右分開的修飾鍵：事件的 keyCode 左右相同，靠 code 分辨，
 * 再給各自的虛擬鍵碼（Shift／Ctrl／Alt／Windows 鍵）。
 */
const SIDED_CODES: Record<string, KeyCode> = {
  ShiftLeft: 0xa0,
  ShiftRight: 0xa1,
  ControlLeft: 0xa2,
  ControlRight: 0xa3,
  AltLeft: 0xa4,
  AltRight: 0xa5,
  MetaLeft: 0x5b,
  MetaRight: 0x5c,
}

/** 按下的鍵換成虛擬鍵碼；無法辨認回傳 null。 */
export function keyOf(event: KeyboardEvent): KeyCode | null {
  const sided = SIDED_CODES[event.code]
  if (sided !== undefined) return sided
  return event.keyCode > 0 && event.keyCode < 0xff ? event.keyCode : null
}

/** 滑鼠按鈕（0 左、1 中、2 右、3 後退、4 前進）換成虛擬鍵碼。 */
const MOUSE_CODES: readonly (KeyCode | undefined)[] = [0x01, 0x04, 0x02, 0x05, 0x06]

export function buttonOf(button: number): KeyCode | null {
  return MOUSE_CODES[button] ?? null
}

/**
 * Shift／Ctrl／Alt 是修飾鍵：通常與別的鍵同按（AltGr 即 Ctrl 加右 Alt），
 * 所以要等它單獨放開時才算選定。
 */
export function isModifier(key: KeyCode): boolean {
  return key >= 0xa0 && key <= 0xa5
}

/**
 * 不能綁定的鍵：滑鼠左／右／中鍵留給玻璃操作，Windows 鍵歸系統，
 * Esc 用來取消選鍵。
 */
const RESERVED: ReadonlySet<KeyCode> = new Set([0x01, 0x02, 0x04, 0x5b, 0x5c, 0x1b])

export function bindable(key: KeyCode): boolean {
  return !RESERVED.has(key)
}

/** 這個編號是否正是某個預設鍵。 */
export function presetOf(key: KeyCode): KeyPreset | null {
  for (const [name, code] of Object.entries(KEY_PRESETS)) {
    if (code === key) return name as KeyPreset
  }
  return null
}

// 向 Windows 問鍵名（配合玩家鍵盤佈局），同一鍵只問一次。
const nameCache = new Map<KeyCode, Promise<string | null>>()

function askWindowsName(key: KeyCode): Promise<string | null> {
  let pending = nameCache.get(key)
  if (!pending) {
    pending = call<string | null>('key_name', { key }).catch(() => null)
    nameCache.set(key, pending)
  }
  return pending
}

/**
 * 給玩家看的鍵名：預設鍵用介面語言的譯名；自選鍵問 Windows
 * （如 Num 4、F9、Q），問不到便顯示十六進位編號。
 */
export function useKeyName(key: KeyCode, words: Words): string {
  const preset = presetOf(key)
  const [answer, setAnswer] = useState<{ key: KeyCode; name: string | null } | null>(null)

  useEffect(() => {
    if (preset) return
    let current = true
    askWindowsName(key).then((name) => {
      if (current) setAnswer({ key, name })
    })
    return () => {
      current = false
    }
  }, [key, preset])

  if (preset) return words.controls.keys[preset]
  if (answer?.key !== key) return '…'
  return answer.name ?? `0x${key.toString(16).toUpperCase().padStart(2, '0')}`
}
