import { type CSSProperties, type PointerEvent, type ReactNode, useCallback, useState } from 'react'
import { useKeyName } from '../keys'
import type { Words } from '../onboarding/words'
import { Panel } from '../room/parts'
import { useWords } from '../room/room'
import { GLOW, openAndClose, useScreenAt, useTour } from '../room/screen'
import {
  type Binding,
  DEFAULT_KEY,
  KEY_PRESETS,
  KEYBIND_IDS,
  type InputMethod,
  type KeybindId,
  type KeyCode,
  type KeyPreset,
  SENSITIVITY,
  type Settings,
} from '../useSettings'
import { KeyButton } from './KeyButton'
import type { PageProps } from './page'
import './Controls.css'

/**
 * YestPlay companion 重寫（第 3 批第一組）：操作方式。
 *
 * 玩家怎樣操作貨車螢幕：按住（或按一下切換）的操作鍵、指標
 * 速度、是否保留貨車原廠資訊列，以及全部按鍵綁定（操作鍵
 * 本身可改為任何鍵，另有音量、播放／暫停、亮度）。
 * 行為與原頁逐項一致，不多不少：
 * - 預設鍵帽四選一（左 Alt／右 Ctrl／滑鼠後退／滑鼠前進），
 *   設定未載入時停用；選中即寫入設定保存。
 * - 指標速度滑桿拖動時數值跟隨，放開才保存；別處改了保存值
 *   會重置拖動顯示。範圍與步進沿用 SENSITIVITY。
 * - 資訊列與切換模式兩個開關即按即保存。
 * - 綁定同一時間只聆聽一項；新鍵與操作鍵相同、或與另一項
 *   以相同方式（單獨／配合操作鍵）綁定相同鍵時拒絕，並以
 *   紅字說明該鍵已綁定至哪項，綁定不被覆寫。
 * - 打字輸入法在此預先選定，進遊戲選欄位時自動切換到該
 *   Windows 輸入法；文案走語言系統（未譯語言英文 fallback）。
 *   useSettings 的儲存邏輯不動，本頁只做顯示與觸發。
 * 不再借用 room 的 Group／Row／Note／KeyChooser／Switch／Slider，
 * 改自家卡片排版；預覽螢幕的光暈與導覽示範原封保留。
 */

export function Controls({ settings: state, cw }: PageProps) {
  const w = cw.controls
  const words = useWords()
  const { settings, update, error } = state
  useScreenAt('home', GLOW.home, null)
  useTour([...openAndClose('music', GLOW.music), ...openAndClose('maps', GLOW.maps)])

  const interaction = settings?.interaction
  return (
    <Panel place="page" title={w.title} sub={w.sub}>
      <div className="cp-controls">
        <section className="cp-controls-card">
          <h2 className="cp-controls-heading">{interaction?.mode === 'toggle' ? w.keyToggle : w.key}</h2>
          <KeyCapChooser
            value={interaction?.key ?? DEFAULT_KEY}
            disabled={!settings}
            words={words}
            choose={(key) => settings && update({ ...settings, interaction: { ...settings.interaction, key } })}
          />
        </section>

        {settings && (
          <section className="cp-controls-card">
            <h2 className="cp-controls-heading">{w.pointer}</h2>
            <SpeedRow
              saved={settings.interaction.sensitivity}
              label={w.speed}
              detail={w.speedDetail}
              save={(sensitivity) => update({ ...settings, interaction: { ...settings.interaction, sensitivity } })}
            />
            <SettingRow title={w.strip} detail={w.stripDetail}>
              <ToggleSwitch
                on={settings.screen.truckStrip === 'auto'}
                label={w.strip}
                change={(on) =>
                  update({ ...settings, screen: { ...settings.screen, truckStrip: on ? 'auto' : 'off' } })
                }
              />
            </SettingRow>
          </section>
        )}

        {settings && (
          <section className="cp-controls-card">
            <h2 className="cp-controls-heading">{w.ime.title}</h2>
            <div className="cp-controls-keys">
              {INPUT_METHODS.map((method) => (
                <button
                  type="button"
                  key={method}
                  className="cp-controls-keycap"
                  data-chosen={(settings.inputMethod ?? 'system') === method || undefined}
                  aria-pressed={(settings.inputMethod ?? 'system') === method}
                  onClick={() => update({ ...settings, inputMethod: method })}
                >
                  <span>{w.ime[method]}</span>
                </button>
              ))}
            </div>
            <p className="cp-controls-note">{w.ime.note}</p>
          </section>
        )}

        {settings && <Keybinds settings={settings} update={update} w={w} />}
        {error && (
          <p className="cp-controls-note" data-tone="bad" role="alert">
            {error}
          </p>
        )}
      </div>
    </Panel>
  )
}

/** 打字輸入法選項次序：先跟隨系統，其後中文輸入法，最後英文。 */
const INPUT_METHODS: InputMethod[] = ['system', 'pinyin', 'cangjie', 'quick', 'zhuyin', 'cantonese', 'english']

/** 預設操作鍵的四個鍵帽：左 Alt、右 Ctrl、滑鼠後退、滑鼠前進。 */
const KEY_CAPS: { preset: KeyPreset; cap(words: Words): ReactNode }[] = [
  { preset: 'leftAlt', cap: (words) => <span className="cp-controls-cap">{words.controls.alt}</span> },
  { preset: 'rightCtrl', cap: (words) => <span className="cp-controls-cap">{words.controls.ctrl}</span> },
  { preset: 'mouseBack', cap: () => <MouseGlyph side="back" /> },
  { preset: 'mouseForward', cap: () => <MouseGlyph side="forward" /> },
]

function KeyCapChooser({
  value,
  disabled,
  words,
  choose,
}: {
  value: KeyCode
  disabled?: boolean
  words: Words
  choose(key: KeyCode): void
}) {
  return (
    <div className="cp-controls-keys">
      {KEY_CAPS.map(({ preset, cap }) => (
        <button
          type="button"
          key={preset}
          className="cp-controls-keycap"
          data-chosen={KEY_PRESETS[preset] === value || undefined}
          aria-pressed={KEY_PRESETS[preset] === value}
          disabled={disabled}
          onClick={() => choose(KEY_PRESETS[preset])}
        >
          {cap(words)}
          <span>{words.controls.keys[preset]}</span>
        </button>
      ))}
    </div>
  )
}

/** 滑鼠側鍵示意：側面按鈕位置分後退（下）與前進（上）。 */
function MouseGlyph({ side }: { side: 'back' | 'forward' }) {
  return (
    <svg
      className="cp-controls-mouse"
      viewBox="0 0 26 40"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.6"
      aria-hidden
    >
      <rect x="3" y="1.5" width="21" height="37" rx="10.5" />
      <path d="M13.5 1.5v11" />
      <rect
        className="cp-controls-mouse-side"
        x="0.5"
        y={side === 'back' ? 19 : 11}
        width="4"
        height="6"
        rx="2"
        stroke="none"
      />
    </svg>
  )
}

/** 一行設定：標題與說明在左，控件在右。 */
function SettingRow({ title, detail, children }: { title: string; detail?: string; children: ReactNode }) {
  return (
    <div className="cp-controls-row">
      <span className="cp-controls-row-text">
        <b title={title}>{title}</b>
        {detail && <span>{detail}</span>}
      </span>
      {children}
    </div>
  )
}

/** 開關：圓鈕滑動，開啟時冰青底（可按的控件本身，不表示狀態色）。 */
function ToggleSwitch({ on, label, change }: { on: boolean; label: string; change(on: boolean): void }) {
  return (
    <button
      type="button"
      role="switch"
      className="cp-controls-switch"
      aria-checked={on}
      aria-label={label}
      data-on={on || undefined}
      onClick={() => change(!on)}
    >
      <i />
    </button>
  )
}

/**
 * 指標速度：滑桿拖動時顯示值跟隨，放開才保存；
 * 保存值在別處被改時，拖動顯示跟隨重置。
 */
function SpeedRow({
  saved,
  label,
  detail,
  save,
}: {
  saved: number
  label: string
  detail: string
  save(value: number): void
}) {
  const [dragging, setDragging] = useState(saved)
  const [lastSaved, setLastSaved] = useState(saved)
  if (saved !== lastSaved) {
    setLastSaved(saved)
    setDragging(saved)
  }
  return (
    <div className="cp-controls-row cp-controls-speed">
      <span className="cp-controls-row-text">
        <b>{label}</b>
        <span>{detail}</span>
      </span>
      <span className="cp-controls-value">{`${dragging.toFixed(1)}×`}</span>
      <SpeedSlider value={dragging} label={label} change={setDragging} commit={save} />
    </div>
  )
}

/** 速度滑桿：拖動或點按定位，數值即時跟隨，放開提交。 */
function SpeedSlider({
  value,
  label,
  change,
  commit,
}: {
  value: number
  label: string
  change(value: number): void
  commit(value: number): void
}) {
  const { min, max, step } = SENSITIVITY
  const valueAt = (event: PointerEvent<HTMLDivElement>) => {
    const box = event.currentTarget.getBoundingClientRect()
    const share = Math.min(1, Math.max(0, (event.clientX - box.left) / box.width))
    return Math.round((min + share * (max - min)) / step) * step
  }
  const share = (value - min) / (max - min)
  return (
    <div
      className="cp-controls-slider"
      role="slider"
      aria-label={label}
      aria-valuemin={min}
      aria-valuemax={max}
      aria-valuenow={value}
      style={{ '--share': share } as CSSProperties}
      onPointerDown={(event) => {
        event.currentTarget.setPointerCapture(event.pointerId)
        event.currentTarget.dataset.dragging = ''
        change(valueAt(event))
      }}
      onPointerMove={(event) => {
        if (event.currentTarget.hasPointerCapture(event.pointerId)) change(valueAt(event))
      }}
      onPointerUp={(event) => {
        delete event.currentTarget.dataset.dragging
        commit(valueAt(event))
      }}
      onPointerCancel={(event) => delete event.currentTarget.dataset.dragging}
    >
      <i className="cp-controls-slider-fill" />
      <i className="cp-controls-slider-thumb" />
    </div>
  )
}

/**
 * 全部按鍵綁定：操作鍵本身（任何鍵，不限鍵帽）、按一下切換
 * 開關，以及音量、播放／暫停、亮度（單獨或配合操作鍵）。
 * 同一時間只聆聽一項；衝突的綁定被拒絕並說明已綁定至哪項。
 */
function Keybinds({
  settings,
  update,
  w,
}: {
  settings: Settings
  update(settings: Settings): void
  w: PageProps['cw']['controls']
}) {
  const words = useWords()
  const [listening, setListening] = useState<KeybindId | 'screen' | null>(null)
  const [refused, setRefused] = useState<string | null>(null)
  const screenKey = settings.interaction.key
  const keyName = useKeyName(screenKey, words)
  const names: Record<KeybindId, string> = {
    volumeUp: w.volumeUp,
    volumeDown: w.volumeDown,
    playPause: w.playPause,
    brightnessDown: w.brightnessDown,
    brightnessUp: w.brightnessUp,
  }

  const listen = useCallback(
    (which: KeybindId | 'screen') => (on: boolean) => {
      setListening(on ? which : null)
      if (on) setRefused(null)
    },
    [],
  )

  // 新綁定與甚麼衝突：操作鍵本身，或另一項以相同方式綁定的同一鍵。
  const clashWith = (binding: Binding, except: KeybindId | 'screen'): string | null => {
    if (except !== 'screen' && binding.key === screenKey) return w.useScreen
    for (const id of KEYBIND_IDS) {
      if (id === except) continue
      const other = settings.keybinds[id]
      const clash = except === 'screen' ? other.key === binding.key : samePress(other, binding)
      if (clash) return names[id]
    }
    return null
  }

  const choose = (which: KeybindId | 'screen') => (binding: Binding) => {
    const taken = clashWith(binding, which)
    if (taken) {
      setRefused(w.inUse.replaceAll('{action}', taken))
      return
    }
    setRefused(null)
    if (which === 'screen') update({ ...settings, interaction: { ...settings.interaction, key: binding.key } })
    else update({ ...settings, keybinds: { ...settings.keybinds, [which]: binding } })
  }

  return (
    <>
      <section className="cp-controls-card">
        <h2 className="cp-controls-heading">{w.keybinds}</h2>
        <SettingRow title={w.useScreen}>
          <KeyButton
            binding={{ key: screenKey, withInteractionKey: false }}
            label={w.useScreen}
            listening={listening === 'screen'}
            listen={listen('screen')}
            choose={choose('screen')}
            words={words}
            pressKey={w.pressKey}
          />
        </SettingRow>
        <SettingRow title={w.toggle} detail={w.toggleDetail.replaceAll('{key}', keyName)}>
          <ToggleSwitch
            on={settings.interaction.mode === 'toggle'}
            label={w.toggle}
            change={(on) =>
              update({ ...settings, interaction: { ...settings.interaction, mode: on ? 'toggle' : 'hold' } })
            }
          />
        </SettingRow>
        {KEYBIND_IDS.map((id) => (
          <SettingRow key={id} title={names[id]}>
            <KeyButton
              binding={settings.keybinds[id]}
              with={screenKey}
              label={names[id]}
              listening={listening === id}
              listen={listen(id)}
              choose={choose(id)}
              words={words}
              pressKey={w.pressKey}
            />
          </SettingRow>
        ))}
      </section>
      <p className="cp-controls-note" data-tone={refused ? 'bad' : 'calm'} role={refused ? 'alert' : undefined}>
        {refused ?? w.keybindsNote.replaceAll('{key}', keyName)}
      </p>
    </>
  )
}

/** 兩個綁定是否以相同方式按下：同一鍵，且同為單獨或配合操作鍵。 */
function samePress(a: Binding, b: Binding): boolean {
  return a.key === b.key && a.withInteractionKey === b.withInteractionKey
}
