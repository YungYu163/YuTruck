import { type ReactNode, useEffect, useLayoutEffect, useMemo, useRef } from 'react'
import { useLanguage, useText } from '../state/text'
import { keyboardLanguage, type ReturnKind } from './layouts'
import { type Typing, useKeyboard } from './store'

interface TextFieldProps {
  /** 在畫面上各欄之間唯一。 */
  id: string
  value: string
  onChange(value: string): void
  /** Enter 鍵（螢幕鍵盤或玩家自有鍵盤）。 */
  onSubmit?(): void
  returnKind?: ReturnKind
  /** 此欄用途，空著時顯示。 */
  hint: string
  /** 給螢幕閱讀器的名稱。 */
  label: string
  /** 文字前的符號（搜尋的放大鏡）。 */
  icon?: ReactNode
  /** 一出現即選取（Safari 地址欄被按：立即輸入、鍵盤升起）。 */
  autoSelect?: boolean
}

/**
 * 鍵盤輸入的文字欄。不是 <input>：頁面永遠沒有電腦鍵盤（遊戲才有），
 * 故自行繪製欄位連游標，由鍵盤（store.ts）寫入。按它即選取並升起鍵盤；
 * 離開畫面時放開。
 */
export function TextField({
  id,
  value,
  onChange,
  onSubmit,
  returnKind = 'done',
  hint,
  label,
  icon,
  autoSelect = false,
}: TextFieldProps) {
  const text = useText()
  const typing = useKeyboard((state) => state.field?.id === id)
  const language = keyboardLanguage(useLanguage())

  // 最新 props，供鍵盤呼叫；以及最後寫入的文字，令快過頁面重繪的按鍵
  // （玩家自有鍵盤）逐鍵在前一鍵之上累積。
  const latest = useRef({ onChange, onSubmit })
  const current = useRef(value)
  useLayoutEffect(() => {
    latest.current = { onChange, onSubmit }
    current.current = value
  })

  // 交給鍵盤的欄位介面：讀寫都經上面的 ref，永遠是最新值。
  const field = useMemo<Typing>(
    () => ({
      id,
      returnKind,
      read: () => current.current,
      write: (next) => {
        current.current = next
        latest.current.onChange(next)
      },
      submit: () => latest.current.onSubmit?.(),
    }),
    [id, returnKind],
  )
  const select = () => useKeyboard.getState().attach(field, language)

  // 離開畫面時放開選取；autoSelect 的一出現即選取（只在掛載時）。
  useEffect(() => () => useKeyboard.getState().detach(field.id), [field])
  useEffect(() => {
    if (autoSelect) select()
  }, [])

  // 長文字顯示其末尾，即正在輸入之處。
  const shown = useRef<HTMLSpanElement>(null)
  useLayoutEffect(() => {
    if (shown.current) shown.current.scrollLeft = shown.current.scrollWidth
  }, [value, typing])

  const clear = () => {
    current.current = ''
    onChange('')
  }

  return (
    <div
      className={typing ? 'text-field typing' : 'text-field'}
      role="textbox"
      aria-label={label}
      onPointerDown={(event) => {
        if (event.button === 0) select()
      }}
    >
      {icon}
      <span ref={shown} className="text-field-text">
        {value}
        {typing && <span className="text-field-caret" aria-hidden />}
        {!value && <span className="text-field-hint">{hint}</span>}
      </span>
      {value && <ClearButton label={text.keyboard.clear} onClear={clear} />}
    </div>
  )
}

/** 清除鈕：按它不選取欄位（stopPropagation），點擊清空文字。 */
function ClearButton({ label, onClear }: { label: string; onClear(): void }) {
  return (
    <button
      type="button"
      tabIndex={-1}
      className="text-field-clear"
      aria-label={label}
      onPointerDown={(event) => event.stopPropagation()}
      onClick={onClear}
    >
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <path d="m7 7 10 10M17 7 7 17" stroke="currentColor" strokeWidth="3" strokeLinecap="round" />
      </svg>
    </button>
  )
}
