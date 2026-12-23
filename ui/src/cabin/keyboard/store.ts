import { create } from 'zustand'
import { postToHost, type TypedEvent, type TypingState } from '../../shared/host'
import { isChinese, type Language } from './layouts'
import { initialKeyboard, type KeyboardState, press, withoutLastWord } from './editing'
import type { Key, ReturnKind } from './layouts'
import { pinyinCandidates } from './pinyin'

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
  /** 系統輸入法組字同步（倉頡／注音等）：自家候選列顯示用。 */
  imeSync: { compose: string; candidates: string[] } | null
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
// 首次開啟輸入欄的選取刷新計時器（見 attach）。
let refreshTimer: ReturnType<typeof setTimeout> | undefined
// 最後寫入的文字（欄 id、內容、時刻）：欄位文字經 React 狀態
// 回讀可能未及更新，同一批事件連續寫入時以此為底，免得後一
// 段覆蓋前一段、選定的字概率遺失。
let lastWrite: { id: string; text: string; at: number } | null = null
// 欄已收起後遲到的選定字（非 ASCII）：暫存待同一欄短時間內
// 重新開啟時補上，不丟字。
let pendingCommit: { id: string; text: string; at: number } | null = null
let lastFieldId: string | null = null

function baseText(field: Typing): string {
  const read = field.read()
  if (
    lastWrite &&
    lastWrite.id === field.id &&
    read !== lastWrite.text &&
    performance.now() - lastWrite.at < 1000
  ) {
    return lastWrite.text
  }
  return read
}

function writeField(field: Typing, text: string) {
  lastWrite = { id: field.id, text, at: performance.now() }
  field.write(text)
}

export const useKeyboard = create<KeyboardStore>()((set, get) => ({
  field: null,
  selection: 0,
  keys: initialKeyboard('en'),
  chosen: null,
  physical: 'off',
  imeSync: null,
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
    // 告知插件頁面鍵盤語言：英文時字母直接上欄位，插件不得
    // 再把字母餵系統拼音（地球鍵切英文卻仍出中文的根因）。
    postToHost({
      type: 'typingEnglish',
      english: !isChinese(get().keys.language),
    })
    lastFieldId = field.id
    if (
      pendingCommit &&
      pendingCommit.id === field.id &&
      performance.now() - pendingCommit.at < 2000
    ) {
      writeField(field, baseText(field) + pendingCommit.text)
    }
    pendingCommit = null
    // 首次開啟輸入欄時主機／插件可能未就緒，選取訊息遺失或
    // 焦點啟用失敗，玩家要點地球鍵來回切換才打到字。350 毫秒
    // 後以新選取編號刷新一次（仍是同一欄才刷），令選取重送、
    // 插件重新接管與啟用焦點，無需玩家切換。打字途中刷新無害：
    // 組字與文字都在頁面，不受選取編號影響。
    clearTimeout(refreshTimer)
    refreshTimer = setTimeout(() => {
      const now = get()
      if (now.field?.id === field.id && now.selection === selection) {
        set({ selection: ++selections })
        // 刷新同時重送語言旗標：首次 attach 訊息若在主機未就緒
        // 時遺失，插件英文旗標與頁面語言不一致，中文組字被當
        // 英文繞過、候選列空白。
        postToHost({
          type: 'typingEnglish',
          english: !isChinese(get().keys.language),
        })
      }
    }, 350)
  },

  detach: (id) => {
    if (get().field?.id === id) {
      lastFieldId = id
      clearTimeout(refreshTimer)
      set({ field: null, selection: 0, imeSync: null })
    }
  },

  press: (key, at = performance.now()) => {
    const { field, keys } = get()
    if (!field) return
    const before = baseText(field)
    const outcome = press(keys, before, key, at)
    const away = outcome.hide || outcome.submit
    set({
      keys: outcome.state,
      chosen: key.kind === 'globe' ? outcome.state.language : get().chosen,
      field: away ? null : field,
      selection: away ? 0 : get().selection,
    })
    if (key.kind === 'globe') {
      // 切語言即清舊同步候選，免英文模式殘留中文橫條或反之。
      set({ imeSync: null })
      postToHost({
        type: 'typingEnglish',
        english: !isChinese(outcome.state.language),
      })
    }
    if (outcome.text !== before) writeField(field, outcome.text)
    if (outcome.submit) field.submit()
  },

  typed: (event) => {
    const { field, flash, keys } = get()
    if (!field) {
      // 選定字在欄收起後才到達：暫存待同一欄重開補上。
      if ('text' in event && lastFieldId && /[^\x00-\x7f]/.test(event.text)) {
        pendingCommit = {
          id: lastFieldId,
          text: (pendingCommit?.id === lastFieldId ? pendingCommit.text : '') + event.text,
          at: performance.now(),
        }
      }
      return
    }
    if ('ime' in event) {
      set({
        imeSync:
          event.ime.compose || event.ime.candidates.length ? event.ime : null,
      })
      return
    }
    if ('text' in event) {
      // 中文鍵盤時，實體鍵盤的小寫字母一律入螢幕鍵盤的拼音組字區
      // （不再要求組字已開始）：Windows 輸入法在遊戲視窗未成功組字時，
      // 外掛送來的只是英文字母，舊做法把它們直接上欄位，玩家實體
      // 鍵盤便只能打英文、候選列永遠不出現。入組字區後打 yinyue
      // 即出候選列，空格選第一候選、數字鍵選對應候選，與點螢幕
      // 鍵盤完全一致，不用再逐個點。Windows 輸入法成功組字時，選定
      // 的中文字不是小寫字母，照舊直接上字（倉頡、粵拼等不受影響）；
      // 想打英文詞按地球鍵切英文鍵盤，或用大寫字母。
      if (isChinese(keys.language) && /^[a-z ]+$/.test(event.text)) {
        for (const char of event.text) {
          get().press(char === ' ' ? { kind: 'space' } : { kind: 'char', char })
        }
        // 不再額外 set flash：每次實體按鍵少一次全鍵盤重繪，反應更快。
        return
      }
      // 組字中按數字鍵選候選（1 是第一候選），與 Windows 輸入法一致。
      if (keys.compose && isChinese(keys.language) && /^[1-9]$/.test(event.text)) {
        const variant = keys.language === 'zh_tw' ? 'hant' : 'hans'
        const candidate = pinyinCandidates(keys.compose, variant)[Number(event.text) - 1]
        if (candidate) {
          get().press({ kind: 'candidate', text: candidate.text, consumed: candidate.consumed })
          set({ flash: { char: event.text, id: (flash?.id ?? 0) + 1 } })
          return
        }
      }
      // 貼上或整段文字：組字中的拼音先原樣上字，再接上文字，不丟字。
      const compose = get().keys.compose
      if (compose) set({ keys: { ...get().keys, compose: '' } })
      writeField(field, baseText(field) + compose + event.text)
      set({ flash: { char: event.text.slice(-1), id: (flash?.id ?? 0) + 1 } })
      return
    }
    // 功能鍵對應到螢幕鍵盤的同等按鍵（刪詞除外，直接改文字）。
    switch (event.key) {
      case 'backspace':
        get().press({ kind: 'delete' })
        break
      case 'wordBackspace':
        // 螢幕鍵盤拼音組字中：Ctrl+Backspace 先清組字拼音。
        if (get().keys.compose) set({ keys: { ...get().keys, compose: '' } })
        else writeField(field, withoutLastWord(baseText(field)))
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
