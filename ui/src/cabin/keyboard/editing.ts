import { capital, deletedWith, type Key, type Language, type Layer, otherLanguage, typedWith } from './layouts'

/** shift 狀態：關、只作用於下一字母、或鎖定（連按兩下大寫鎖定）。 */
export type Shift = 'off' | 'once' | 'locked'

export interface KeyboardState {
  layer: Layer
  shift: Shift
  /** 正在顯示的鍵盤：該語言自有，或英文（地球鍵在兩者間切換）。 */
  language: Language
  /** 該語言自有的鍵盤。 */
  own: Language
  /** shift 上次被按的時間（毫秒），用來分辨連按兩下。 */
  shiftTappedAt: number | null
}

/** 第二下 shift 在第一下之後多久內算連按鎖定，毫秒（iOS 手感）。 */
export const DOUBLE_TAP_MS = 350

export function initialKeyboard(language: Language, own: Language = language): KeyboardState {
  return { layer: 'letters', shift: 'off', language, own, shiftTappedAt: null }
}

/** 一次按鍵的結果：之後的鍵盤與文字，以及是否送出或收起鍵盤。 */
export interface Outcome {
  state: KeyboardState
  text: string
  submit?: boolean
  hide?: boolean
}

/** 打字元鍵：字母層且 shift 開著時變大寫；shift 只作用一次的打完即關。 */
function pressChar(state: KeyboardState, text: string, char: string): Outcome {
  const upper = state.layer === 'letters' && state.shift !== 'off'
  return {
    state: state.shift === 'once' ? { ...state, shift: 'off' } : state,
    text: typedWith(state.language, text, upper ? capital(char, state.language) : char),
  }
}

/** 按 shift：once 狀態下短時間內再按是鎖定，否則 off 與 once 互換。 */
function pressShift(state: KeyboardState, text: string, at: number): Outcome {
  const doubleTap = state.shift === 'once' && state.shiftTappedAt !== null && at - state.shiftTappedAt <= DOUBLE_TAP_MS
  const shift: Shift = doubleTap ? 'locked' : state.shift === 'off' ? 'once' : 'off'
  return { state: { ...state, shift, shiftTappedAt: at }, text }
}

/** 在已打文字 text 的情況下按 key（時間 at，毫秒）。 */
export function press(state: KeyboardState, text: string, key: Key, at: number): Outcome {
  switch (key.kind) {
    case 'char':
      return pressChar(state, text, key.char)
    case 'space':
      // 如 iPhone：數字或符號後按空格，回到字母層。
      return { state: { ...state, layer: 'letters' }, text: `${text} ` }
    case 'delete':
      return { state, text: deletedWith(state.language, text) ?? withoutLast(text) }
    case 'shift':
      return pressShift(state, text, at)
    case 'layer':
      return { state: { ...state, layer: key.to, shift: 'off' }, text }
    case 'globe':
      return {
        state: { ...state, language: otherLanguage(state.language, state.own), layer: 'letters', shift: 'off' },
        text,
      }
    case 'return':
      return { state, text, submit: true }
    case 'hide':
      return { state, text, hide: true }
  }
}

const graphemes = new Intl.Segmenter(undefined, { granularity: 'grapheme' })

/** 去掉最後一個「讀者眼中的字元」的文字（旗幟或帶重音字母算一個）。 */
export function withoutLast(text: string): string {
  let last = 0
  for (const { index } of graphemes.segment(text)) last = index
  return text.slice(0, last)
}

/** 去掉最後一個詞及其後空格的文字（玩家自有鍵盤的 Ctrl+Backspace）。 */
export function withoutLastWord(text: string): string {
  return text.replace(/\S*\s*$/u, '')
}
