import { type CSSProperties, type PointerEvent as ReactPointerEvent, useEffect, useRef, useState } from 'react'
import { useLive } from '../state/store'
import { useText } from '../state/text'
import { DeleteGlyph, GlobeGlyph, HideGlyph, KeysGlyph, ShiftGlyph } from './glyphs'
import { capital, type Key, keyRows, type Language, type ReturnKind } from './layouts'
import { useKeyboard } from './store'
import './keyboard.css'

/** 長按刪除：多久後開始重複、之後每隔多久，毫秒。 */
const REPEAT_AFTER_MS = 450
const REPEAT_EVERY_MS = 90

/** 換層鍵的標籤：它帶去的那一層。 */
const LAYER_LABELS = { letters: 'ABC', numbers: '123', symbols: '#+=' } as const

type Text = ReturnType<typeof useText>

/**
 * 螢幕鍵盤，iOS 26 風格：欄位被選取時（store.ts）由 CarPlay 區域底部
 * 升起的玻璃面板，按鍵圓角半透明。字母按住時在鍵上方氣泡顯示、放手
 * 才打入，按錯可先滑到正確的鍵；shift 與刪除即時作用，刪除長按重複。
 * 由指標驅動（互動鍵的滑鼠）。
 *
 * 車輛停定時玩家自有鍵盤亦可輸入（遊戲外掛的 typing）：頂部提示條
 * 說明（或行駛中暫停）。其按鍵不在此顯示氣泡（2026-11-09 定案：
 * 氣泡只給螢幕上按的鍵）。
 */
export function Keyboard() {
  const field = useKeyboard((state) => state.field)
  const keys = useKeyboard((state) => state.keys)
  const physical = useKeyboard((state) => state.physical)
  const moving = useLive((state) => (state.telemetry ? Math.abs(state.telemetry.speed) * 3.6 > 1 : false))
  const text = useText()
  // Enter 鍵在鍵盤收起期間保持其名稱。
  const [returnKind, setReturnKind] = useState<ReturnKind>('done')
  if (field && field.returnKind !== returnKind) setReturnKind(field.returnKind)

  // 按住的鍵（行:序），按住並停在其鍵上期間。
  const [held, setHeld] = useState<string | null>(null)
  // 指標已在鍵盤按下且未放開：可在鍵與鍵之間滑動。
  const down = useRef(false)
  const panel = useRef<HTMLDivElement>(null)
  const repeat = useRef<ReturnType<typeof setTimeout> | undefined>(undefined)
  const stopRepeat = () => clearTimeout(repeat.current)
  useEffect(() => {
    const letGo = () => {
      down.current = false
      setHeld(null)
      stopRepeat()
    }
    window.addEventListener('pointerup', letGo)
    window.addEventListener('pointercancel', letGo)
    return () => {
      window.removeEventListener('pointerup', letGo)
      window.removeEventListener('pointercancel', letGo)
      stopRepeat()
    }
  }, [])
  // 按住鍵時鍵盤被收起：視作放手。
  if (!field && held) setHeld(null)

  const press = (key: Key) => useKeyboard.getState().press(key)
  const startDeleting = () => {
    press({ kind: 'delete' })
    const again = (wait: number) => {
      repeat.current = setTimeout(() => {
        press({ kind: 'delete' })
        again(REPEAT_EVERY_MS)
      }, wait)
    }
    again(REPEAT_AFTER_MS)
  }

  const chip = chipText(physical, moving, text)
  const rows = keyRows(keys.language, keys.layer, keys.own !== 'en')
  // 按鍵寬度以第一行為準：其餘行在其下置中。
  const style = { '--across': rows[0].length } as CSSProperties
  const shiftOn = keys.layer === 'letters' && keys.shift !== 'off'

  return (
    <div
      ref={panel}
      className={`keyboard glass ${keys.layer}${field ? ' shown' : ''}`}
      style={style}
      aria-hidden={!field}
      inert={!field}
    >
      {chip && (
        <div className={physical === 'typing' ? 'keyboard-chip typing' : 'keyboard-chip'} role="status">
          <KeysGlyph />
          {chip}
        </div>
      )}
      {rows.map((row, r) => (
        <div key={r} className={r === rows.length - 1 ? 'keyboard-row bottom' : 'keyboard-row'}>
          {row.map((key, i) => (
            <KeyboardKey
              key={`${r}:${i}`}
              face={key}
              held={held === `${r}:${i}`}
              shift={keys.shift}
              shiftOn={shiftOn}
              language={keys.language}
              returnKind={returnKind}
              text={text}
              onDown={(event) => {
                if (event.button !== 0) return
                down.current = true
                if (key.kind === 'shift') press(key)
                else if (key.kind === 'delete') startDeleting()
                if (!isImmediate(key)) setHeld(`${r}:${i}`)
              }}
              onEnter={(event) => {
                if (!isImmediate(key) && down.current && (event.buttons & 1) !== 0) setHeld(`${r}:${i}`)
              }}
              onLeave={() => {
                if (held === `${r}:${i}`) setHeld(null)
                if (key.kind === 'delete') stopRepeat()
              }}
              onUp={() => {
                if (held === `${r}:${i}`) press(key)
              }}
            />
          ))}
        </div>
      ))}
    </div>
  )
}

/** 實體鍵盤提示條的文字；無提示時 null。 */
function chipText(physical: string, moving: boolean, text: Text): string | null {
  if (physical === 'typing') return text.keyboard.typingWithKeyboard
  if (physical !== 'paused') return null
  return moving ? text.keyboard.pausedWhileDriving : text.keyboard.selectToType
}

/** shift 與刪除按下即作用；其餘鍵在放手且停在其上時作用。 */
function isImmediate(key: Key): boolean {
  return key.kind === 'shift' || key.kind === 'delete'
}

interface KeyboardKeyProps {
  face: Key
  held: boolean
  shift: 'off' | 'once' | 'locked'
  shiftOn: boolean
  language: Language
  returnKind: ReturnKind
  text: Text
  onDown(event: ReactPointerEvent<HTMLButtonElement>): void
  onEnter(event: ReactPointerEvent<HTMLButtonElement>): void
  onLeave(): void
  onUp(): void
}

/** 一顆按鍵：鍵面、按住字元鍵時的氣泡、功能鍵的圖標或標籤。 */
function KeyboardKey({ face, held, shift, shiftOn, language, returnKind, text, onDown, onEnter, onLeave, onUp }: KeyboardKeyProps) {
  return (
    <button
      type="button"
      tabIndex={-1}
      className={keyClass(face, shift !== 'off')}
      aria-label={keyName(face, text)}
      onPointerDown={onDown}
      onPointerEnter={onEnter}
      onPointerLeave={onLeave}
      onPointerUp={onUp}
    >
      <KeyFace face={face} shiftOn={shiftOn} language={language} />
      {face.kind === 'char' && held && (
        <span className="key-bubble" aria-hidden>
          <KeyFace face={face} shiftOn={shiftOn} language={language} />
        </span>
      )}
      {face.kind === 'shift' && <ShiftGlyph shift={shift} />}
      {face.kind === 'delete' && <DeleteGlyph />}
      {face.kind === 'globe' && <GlobeGlyph />}
      {face.kind === 'hide' && <HideGlyph />}
      {face.kind === 'space' && text.keyboard.space}
      {face.kind === 'return' && text.keyboard.returnKey[returnKind]}
      {face.kind === 'layer' && LAYER_LABELS[face.to]}
    </button>
  )
}

/** 字元鍵的鍵面：其字元，shift 開著時大寫。 */
function KeyFace({ face, shiftOn, language }: { face: Key; shiftOn: boolean; language: Language }) {
  if (face.kind !== 'char') return null
  return <>{shiftOn ? capital(face.char, language) : face.char}</>
}

/** 各類按鍵的 class（shift 開著時多 on）。 */
function keyClass(key: Key, shiftOn: boolean): string {
  switch (key.kind) {
    case 'char':
      return 'key'
    case 'space':
      return 'key space'
    case 'return':
      return 'key return'
    case 'shift':
      return shiftOn ? 'key fn wide shift on' : 'key fn wide shift'
    case 'delete':
      return 'key fn wide'
    case 'layer':
      return 'key fn wide label'
    case 'globe':
    case 'hide':
      return 'key fn'
  }
}

/** 按鍵給螢幕閱讀器的名稱（鍵面是符號時）。 */
function keyName(key: Key, text: Text): string | undefined {
  switch (key.kind) {
    case 'shift':
      return text.keyboard.shift
    case 'delete':
      return text.keyboard.delete
    case 'globe':
      return text.keyboard.nextKeyboard
    case 'hide':
      return text.keyboard.hide
    default:
      return undefined
  }
}
