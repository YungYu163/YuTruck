import { create } from 'zustand'
import type { TypedEvent, TypingState } from '../../shared/host'
import type { Language } from './layouts'
import { initialKeyboard, type KeyboardState, press, withoutLastWord } from './editing'
import type { Key, ReturnKind } from './layouts'

/** 正在輸入的文字欄：如何讀寫其文字，以及其 Enter 鍵的作用。 */
export interface Typing {
  id: string
  returnKind: ReturnKind
  read(): string
  write(text: string): void
  submit(): void
}

interface KeyboardStore {
  /** 鍵盤正在輸入的欄；鍵盤收起時為 null。 */
  field: Typing | null
  /** 該欄的選取編號：每次選取都變（0 表示無），令玩家自有鍵盤只輸入
   * 車輛停定時選取的欄（由遊戲外掛決定）。 */
  selection: number
  keys: KeyboardState
  /** 玩家以地球鍵切換到的語言，整個工作階段記住。 */
  chosen: Language | null
  /** 玩家自有鍵盤是否正輸入該欄（主機告知）。 */
  physical: TypingState
  /** 玩家自有鍵盤最後打的字元，令其按鍵亮起（每次新 id）。 */
  flash: { char: string; id: number } | null
  /** 開始輸入 field（選取它）：鍵盤升起，用 language（遊戲語言），
   * 除非玩家已切換過。 */
  attach(field: Typing, language: Language): void
  /** 停止輸入 id 欄（若鍵盤正輸入它）：鍵盤收起。 */
  detach(id: string): void
  /** 按螢幕鍵盤一鍵（時間 at，毫秒）。 */
  press(key: Key, at?: number): void
  /** 玩家在自有鍵盤打的內容。 */
  typed(event: TypedEvent): void
}

// 選取編號計數：每次選取遞增，永不重用。
let selections = 0

export const useKeyboard = create<KeyboardStore>()((set, get) => ({
  field: null,
  selection: 0,
  keys: initialKeyboard('en'),
  chosen: null,
  physical: 'off',
  flash: null,

  attach: (field, language) => {
    const { field: current, chosen } = get()
    // 新選取的欄由字母層開始，用玩家語言（或玩家切換到的英文）；
    // 再次選取同一欄則保持鍵盤原狀。無論如何都是新選取，
    // 玩家自有鍵盤可以輸入。
    const selection = ++selections
    const start = chosen === 'en' || chosen === language ? chosen : language
    if (current?.id === field.id) set({ field, selection })
    else set({ field, selection, keys: initialKeyboard(start, language) })
  },

  detach: (id) => {
    if (get().field?.id === id) set({ field: null, selection: 0 })
  },

  press: (key, at = performance.now()) => {
    const { field, keys } = get()
    if (!field) return
    const before = field.read()
    const outcome = press(keys, before, key, at)
    const away = outcome.hide || outcome.submit
    set({
      keys: outcome.state,
      chosen: key.kind === 'globe' ? outcome.state.language : get().chosen,
      field: away ? null : field,
      selection: away ? 0 : get().selection,
    })
    if (outcome.text !== before) field.write(outcome.text)
    if (outcome.submit) field.submit()
  },

  typed: (event) => {
    const { field, flash } = get()
    if (!field) return
    if ('text' in event) {
      // 實體鍵盤文字直接上字：中文經 Windows 輸入法組字選字後，
      // 選定的字由外掛程式直接送到這裏（拼音、倉頡、注音皆可）。
      field.write(field.read() + event.text)
      set({ flash: { char: event.text.slice(-1), id: (flash?.id ?? 0) + 1 } })
      return
    }
    // 功能鍵對應到螢幕鍵盤的同等按鍵（刪詞除外，直接改文字）。
    switch (event.key) {
      case 'backspace':
        get().press({ kind: 'delete' })
        break
      case 'wordBackspace':
        field.write(withoutLastWord(field.read()))
        break
      case 'enter':
        get().press({ kind: 'return' })
        break
      case 'escape':
        get().press({ kind: 'hide' })
        break
    }
  },
}))
