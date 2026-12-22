import {
  capital,
  deletedWith,
  isChinese,
  type Key,
  type Language,
  type Layer,
  otherLanguage,
  typedWith,
} from './layouts'
import { pinyinCandidates } from './pinyin'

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
  /** 中文拼音組字中、未上字的拼音字母（其他鍵盤為空）。 */
  compose: string
}

/** 第二下 shift 在第一下之後多久內算連按鎖定，毫秒（iOS 手感）。 */
export const DOUBLE_TAP_MS = 350

export function initialKeyboard(language: Language, own: Language = language): KeyboardState {
  return { layer: 'letters', shift: 'off', language, own, shiftTappedAt: null, compose: '' }
}

/** 一次按鍵的結果：之後的鍵盤與文字，以及是否送出或收起鍵盤。 */
export interface Outcome {
  state: KeyboardState
  text: string
  submit?: boolean
  hide?: boolean
}

/**
 * 打字元鍵：字母層且 shift 開著時變大寫；shift 只作用一次的打完即關。
 * 中文拼音鍵盤的小寫字母先入組字區（候選列選字才上字）；大寫、數字與
 * 符號則先把組字中的拼音原樣上字，再打該字元（英文詞、縮寫照打）。
 */
function pressChar(state: KeyboardState, text: string, char: string): Outcome {
  const upper = state.layer === 'letters' && state.shift !== 'off'
  const next = state.shift === 'once' ? { ...state, shift: 'off' as const } : state
  if (isChinese(state.language) && state.layer === 'letters' && !upper && /^[a-z]$/.test(char)) {
    return { state: { ...next, compose: (state.compose + char).slice(0, 24) }, text }
  }
  const flushed = state.compose ? text + state.compose : text
  return {
    state: { ...next, compose: '' },
    text: typedWith(state.language, flushed, upper ? capital(char, state.language) : char),
  }
}

/** 組字中的第一候選上字（空格／Enter 用）；無候選則拼音原樣上字。 */
function commitFirst(state: KeyboardState, text: string): Outcome {
  const variant = state.language === 'zh_tw' ? 'hant' : 'hans'
  const first = pinyinCandidates(state.compose, variant)[0]
  if (!first) return { state: { ...state, compose: '' }, text: text + state.compose }
  return { state: { ...state, compose: state.compose.slice(first.consumed) }, text: text + first.text }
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
    case 'candidate':
      return { state: { ...state, compose: state.compose.slice(key.consumed) }, text: text + key.text }
    case 'space': {
      // 中文組字中：空格選第一候選（餘下拼音繼續組字）。
      if (state.compose) {
        const committed = commitFirst(state, text)
        return { ...committed, state: { ...committed.state, layer: 'letters' } }
      }
      // 如 iPhone：數字或符號後按空格，回到字母層。
      return { state: { ...state, layer: 'letters' }, text: `${text} ` }
    }
    case 'delete':
      // 中文組字中：刪除先退拼音字母，退完才刪文字。
      if (state.compose) return { state: { ...state, compose: state.compose.slice(0, -1) }, text }
      return { state, text: deletedWith(state.language, text) ?? withoutLast(text) }
    case 'shift':
      return pressShift(state, text, at)
    case 'layer':
      return { state: { ...state, layer: key.to, shift: 'off' }, text }
    case 'globe':
      // 切換鍵盤前，組字中的拼音原樣上字，不丟字。
      return {
        state: {
          ...state,
          language: otherLanguage(state.language, state.own),
          layer: 'letters',
          shift: 'off',
          compose: '',
        },
        text: text + state.compose,
      }
    case 'return':
      // 中文組字中：Enter 先上第一候選，不送出；再按 Enter 才送出。
      if (state.compose) return commitFirst(state, text)
      return { state, text, submit: true }
    case 'hide':
      return { state: { ...state, compose: '' }, text: text + state.compose, hide: true }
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
