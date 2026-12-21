import { type CSSProperties, type PointerEvent, type ReactNode, useContext } from 'react'
import { hvtMapMessage } from '../../cabin/maps/blockedMap'
import { count, fill, list, percent, type Words } from '../onboarding/words'
import type { ProfileCheck } from '../setup'
import type { MapStage, MapStatus } from '../useHostStatus'
import { KEY_PRESETS, type KeyCode, type KeyPreset } from '../useSettings'
import { headline, MAP_STAGES, n, RoomText, useWords, WordsContext } from './room'
import { useScreen } from './screen'

/*
 * 房間介面共用零件（B 組自家重寫）。
 *
 * 分工如下：
 *  - 版面：Panel 負責一頁的標題、副題、內容與底部動作；
 *  - 清單：Group／Row／Note 組成分組列表；
 *  - 狀態：Tick／Cross／Status／Checking／MapProgress／ProfileRow 表達進度與結果；
 *  - 控件：Button／KeyChooser／Switch／CheckBox／Slider 接收玩家操作。
 *
 * class 名與 data 屬性是與樣式表之間的約定，重寫時逐一保留，不在此更名。
 */

/** 布林旗標轉成 data 屬性值：開時為 true，關時不輸出該屬性。 */
const flag = (value?: boolean): true | undefined => value || undefined

/* ------------------------------------------------------------------ 小圖標 */

/** 返回箭嘴（向左的 chevron），只供 Panel 的返回鈕使用。 */
function ChevronLeft() {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2.2"
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <path d="M14.5 5.5L8 12l6.5 6.5" />
    </svg>
  )
}

/** 完成剔號；done 為真時樣式表會播放入場描繪動畫。 */
export function Tick({ done }: { done?: boolean }) {
  return (
    <svg
      className="ob-tick"
      data-done={flag(done)}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2.6"
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <path d="M5 12.5l4.5 4.5L19 7.5" />
    </svg>
  )
}

/** 交叉號：表示此項對玩家不可用（例如地圖被封鎖、建立失敗）。 */
export function Cross() {
  return (
    <svg
      className="ob-tick"
      data-cross
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2.6"
      strokeLinecap="round"
    >
      <path d="M7 7l10 10" />
      <path d="M17 7L7 17" />
    </svg>
  )
}

/** 細小狀態圓點，色調由 tone 決定。 */
export function Status({ tone }: { tone: 'good' | 'bad' | 'busy' | 'idle' }) {
  return <i className="ob-status" data-tone={tone} />
}

/** 列尾的等待轉圈：查詢進行中（例如確認登入狀態）時顯示。 */
export function Checking() {
  return <span className="ob-spinner ob-row-spinner" aria-hidden />
}

/* ------------------------------------------------------------------ 版面 */

/**
 * 一頁的文字版面。
 * 標題逐字升起：headline 把標題拆成詞與字，每字按其全域序號（word.start + 字序）
 * 取得入場次序 n()，樣式表據此錯開動畫；標題更換時以 title 作 key 整段重播。
 * place 決定版面位置（螢幕旁／螢幕下／陪伴頁），離場狀態跟隨螢幕的 leaving。
 */
export function Panel(props: {
  place: 'side' | 'below' | 'page'
  title: string
  sub?: ReactNode
  children?: ReactNode
  back?: () => void
  action?: ReactNode
}) {
  const { place, title, sub, children, back, action } = props
  const screen = useScreen()
  const text = useContext(RoomText)
  const words = headline(title, text.locale)

  return (
    <section className="ob-words" data-place={place} data-leaving={flag(screen.leaving)}>
      <h1 key={title} className="ob-letters" aria-label={title}>
        {words.map((word, wordIndex) => (
          <span key={wordIndex} className="ob-word" aria-hidden>
            {word.letters.map((letter, letterIndex) => (
              <span key={letterIndex} style={n(word.start + letterIndex)}>
                {letter}
              </span>
            ))}
          </span>
        ))}
      </h1>

      {sub && (
        <p className="ob-sub ob-in" style={n(3)}>
          {sub}
        </p>
      )}

      {children && <div className="ob-content">{children}</div>}

      {(back || action) && (
        <div className="ob-actions ob-in" style={n(6)}>
          {back && (
            <button type="button" className="ob-back" onClick={back} aria-label={text.back}>
              <ChevronLeft />
            </button>
          )}
          {action}
        </div>
      )}
    </section>
  )
}

/**
 * 膠囊按鈕。busy 時在文字前加轉圈並同時禁用，避免重複觸發；
 * glass／small／danger 只切換外觀旗標，不影響行為。
 */
export function Button(props: {
  children: ReactNode
  onClick(): void
  disabled?: boolean
  busy?: boolean
  glass?: boolean
  small?: boolean
  danger?: boolean
}) {
  const { children, onClick, disabled, busy, glass, small, danger } = props
  return (
    <button
      type="button"
      className="ob-button"
      data-glass={flag(glass)}
      data-small={flag(small)}
      data-danger={flag(danger)}
      onClick={onClick}
      disabled={disabled || busy}
    >
      {busy ? <span className="ob-spinner" /> : null}
      {children}
    </button>
  )
}

/* ------------------------------------------------------------------ 清單 */

/**
 * 一組列及其標題。place 是入場次序，標題與群組共用同一次序；
 * disabled 時整組變灰並以 inert 截斷所有點擊與焦點。
 */
export function Group(props: { title?: string; children: ReactNode; place: number; disabled?: boolean }) {
  const { title, children, place, disabled } = props
  const order = n(place)
  return (
    <>
      {title ? (
        <p className="ob-group-title ob-in" data-disabled={flag(disabled)} style={order}>
          {title}
        </p>
      ) : null}
      <div className="ob-group ob-in" data-disabled={flag(disabled)} inert={flag(disabled)} style={order}>
        {children}
      </div>
    </>
  )
}

/**
 * 清單一列：左邊標題（及可選說明），右邊可選數值與附件（accessory）。
 * 有 onClick 時整列是按鈕（另帶 link／danger 旗標），否則是純展示的 div；
 * 兩種形態都回報 hover（指標移入），wrap 讓標題完整換行而非截斷。
 */
export function Row(props: {
  title: string
  detail?: string
  value?: string
  accessory?: ReactNode
  onClick?: () => void
  link?: boolean
  danger?: boolean
  wrap?: boolean
  hover?: () => void
}) {
  const { title, detail, value, accessory, onClick, link, danger, wrap, hover } = props

  const inner = (
    <>
      <span className="ob-row-text">
        <b title={title}>{title}</b>
        {detail ? <span>{detail}</span> : null}
      </span>
      {value ? <span className="ob-row-value">{value}</span> : null}
      {accessory}
    </>
  )

  if (!onClick) {
    return (
      <div className="ob-row" data-wrap={flag(wrap)} onPointerEnter={hover}>
        {inner}
      </div>
    )
  }
  return (
    <button
      type="button"
      className="ob-row"
      data-link={flag(link)}
      data-danger={flag(danger)}
      data-wrap={flag(wrap)}
      onClick={onClick}
      onPointerEnter={hover}
    >
      {inner}
    </button>
  )
}

/** 群組下方的附註；disabled 時跟隨群組一起變灰。 */
export function Note(props: { tone?: 'bad' | 'calm'; children: ReactNode; disabled?: boolean }) {
  return (
    <p className="ob-note ob-in" data-tone={props.tone} data-disabled={flag(props.disabled)} style={n(5)}>
      <span>{props.children}</span>
    </p>
  )
}

/* ------------------------------------------------------------------ 地圖進度 */

/**
 * 地圖建立進度：大百分比、進度條，以及逐階段加入清單的狀態列。
 * 已完成的階段打剔並顯示完成文案；進行中的階段顯示工作指示與進行中文案；
 * finished 時視為到達最後階段且全部完成，百分比與條寬都取滿格。
 */
export function MapProgress(props: { shown: number; stage: MapStage | null; finished: boolean }) {
  const words = useWords()
  const { shown, stage, finished } = props

  const fraction = finished ? 1 : shown
  const reached = finished ? MAP_STAGES.length - 1 : MAP_STAGES.findIndex((known) => known.stage === stage)
  const visibleStages = MAP_STAGES.slice(0, reached + 1)

  return (
    <div className="ob-build ob-in" style={n(4)}>
      <span className="ob-percent">{percent(words, fraction)}</span>
      <i className="ob-bar">
        <i style={{ width: `${fraction * 100}%` }} />
      </i>
      <ol className="ob-stages">
        {visibleStages.map(({ stage: each }, at) => {
          const over = finished || at < reached
          const stageWords = words.map.stages[each]
          return (
            <li key={each} data-now={flag(!over)}>
              {over ? <Tick done /> : <i className="ob-working" />}
              <span>{over ? stageWords.done : stageWords.now}</span>
            </li>
          )
        })}
      </ol>
    </div>
  )
}

/**
 * 玩家檔案所玩的地圖名稱（文字版）：
 * 官方基礎地圖（europe／usa）用本地化名稱，獨立地圖用其原名；
 * 若有地圖模組，再以 withMods 句式把模組清單接上。
 */
export function mapOf(words: Words, profile: ProfileCheck): string {
  const check = words.check
  const isBaseMap = profile.map === 'europe' || profile.map === 'usa'
  const mapName = isBaseMap ? check.baseMap : profile.map
  if (!profile.mapMods.length) return mapName
  return fill(check.withMods, { map: mapName, mods: list(words, profile.mapMods) })
}

/**
 * 一個玩家檔案及其地圖狀態的一列。判定次序：
 *  1. HVT 地圖或主機回報 notAllowed → 交叉號 + 封鎖說明（優先於一切）；
 *  2. 建立失敗 → 交叉號 + 錯誤訊息；
 *  3. 其餘 → 地圖名稱，附不可讀模組提示與建立中百分比；
 *     尚在等待／建立（有狀態但未 ready）顯示轉圈，否則打剔。
 * leftOut 是地圖建立時被略過的模組名：有名字時逐一列出，
 * 未建立前則只報檢查階段數到的不可讀數量。
 */
export function ProfileRow(props: { profile: ProfileCheck; map?: MapStatus; leftOut?: string[] }) {
  const { profile, map: state, leftOut = [] } = props
  const { words, code } = useContext(WordsContext)
  const check = words.check

  if (profile.hvtMap || state?.state === 'notAllowed') {
    return <Row title={profile.name} detail={hvtMapMessage(code)} accessory={<Cross />} />
  }
  if (state?.state === 'failed') {
    return <Row title={profile.name} detail={state.error} accessory={<Cross />} />
  }

  let unreadableNote = ''
  if (leftOut.length) {
    unreadableNote = ` (${count(words, check.unreadable, leftOut.length)}: ${list(words, leftOut)})`
  } else if (profile.unreadable > 0) {
    unreadableNote = ` (${count(words, check.unreadable, profile.unreadable)})`
  }

  const buildingNote = state?.state === 'building' ? ` · ${percent(words, state.done)}` : ''
  const waiting = state !== undefined && state.state !== 'ready'

  return (
    <Row
      title={profile.name}
      detail={`${mapOf(words, profile)}${unreadableNote}${buildingNote}`}
      accessory={waiting ? <Checking /> : <Tick done />}
    />
  )
}

/* ------------------------------------------------------------------ 按鍵選擇 */

/** 滑鼠側鍵圖示：side 決定側鍵小方塊的上下位置（back 在下、forward 在上）。 */
function MouseGlyph({ side }: { side: 'back' | 'forward' }) {
  return (
    <svg className="ob-mouse" viewBox="0 0 26 40" fill="none" stroke="currentColor" strokeWidth="1.6">
      <rect x="3" y="1.5" width="21" height="37" rx="10.5" />
      <path d="M13.5 1.5v11" />
      <rect className="side" x="0.5" y={side === 'back' ? 19 : 11} width="4" height="6" rx="2" stroke="none" />
    </svg>
  )
}

/** 四個可選的按住鍵：鍵盤兩鍵顯示鍵帽文字，滑鼠兩鍵顯示側鍵圖示。次序固定。 */
const KEY_CHOICES: { preset: KeyPreset; cap: (words: Words) => ReactNode }[] = [
  { preset: 'leftAlt', cap: (words) => <span className="ob-cap">{words.controls.alt}</span> },
  { preset: 'rightCtrl', cap: (words) => <span className="ob-cap">{words.controls.ctrl}</span> },
  { preset: 'mouseBack', cap: () => <MouseGlyph side="back" /> },
  { preset: 'mouseForward', cap: () => <MouseGlyph side="forward" /> },
]

/**
 * 按住鍵選擇器：四個鍵帽按鈕，現選者以 data-chosen 呈現按下狀態；
 * 點選即以該預設對應的 KeyCode 回報 choose。
 */
export function KeyChooser(props: { value: KeyCode; disabled?: boolean; place: number; choose(key: KeyCode): void }) {
  const words = useWords()
  const { value, disabled, place, choose } = props
  return (
    <div className="ob-keys ob-in" style={n(place)}>
      {KEY_CHOICES.map(({ preset, cap }) => {
        const code = KEY_PRESETS[preset]
        return (
          <button
            type="button"
            key={preset}
            className="ob-key"
            data-chosen={flag(code === value)}
            disabled={disabled}
            onClick={() => choose(code)}
          >
            {cap(words)}
            {words.controls.keys[preset]}
          </button>
        )
      })}
    </div>
  )
}

/* ------------------------------------------------------------------ 開關與滑桿 */

/** 開關：role switch，aria-checked 與 data-on 同步反映 on，點選回報相反值。 */
export function Switch(props: { on: boolean; disabled?: boolean; label: string; change(on: boolean): void }) {
  const { on, disabled, label, change } = props
  return (
    <button
      type="button"
      role="switch"
      className="ob-switch"
      aria-checked={on}
      aria-label={label}
      data-on={flag(on)}
      disabled={disabled}
      onClick={() => change(!on)}
    >
      <i />
    </button>
  )
}

/** 剔選框：role checkbox，開啟時圓環內顯示剔號，點選回報相反值。 */
export function CheckBox(props: { on: boolean; label: string; change(on: boolean): void }) {
  const { on, label, change } = props
  return (
    <button
      type="button"
      role="checkbox"
      className="ob-check"
      aria-checked={on}
      aria-label={label}
      data-on={flag(on)}
      onClick={() => change(!on)}
    >
      {on ? (
        <svg
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="3"
          strokeLinecap="round"
          strokeLinejoin="round"
        >
          <path d="M6 12.5l4 4L18 8" />
        </svg>
      ) : null}
    </button>
  )
}

/**
 * 滑桿：以指標位置換算數值（夾在軌道範圍內、按 step 取整）。
 * 按下即捕捉指標（pointer capture）並標記 data-dragging，拖動期間即時 change；
 * 放開時移除標記並 commit 最終值；取消（pointercancel）只移除標記、不 commit。
 * --share 是目前值在 min–max 之間的比例，供樣式表定位填充與滑塊。
 */
export function Slider(props: {
  value: number
  min: number
  max: number
  step: number
  label: string
  change(value: number): void
  commit(value: number): void
}) {
  const { value, min, max, step, label, change, commit } = props

  /** 指標目前位置對應的數值：先算軌道比例（0–1），再映射到數值並按 step 取整。 */
  const valueAt = (event: PointerEvent<HTMLDivElement>): number => {
    const box = event.currentTarget.getBoundingClientRect()
    const share = Math.min(1, Math.max(0, (event.clientX - box.left) / box.width))
    return Math.round((min + share * (max - min)) / step) * step
  }

  const share = (value - min) / (max - min)

  return (
    <div
      className="ob-slider"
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
      <i className="ob-slider-fill" />
      <i className="ob-slider-thumb" />
    </div>
  )
}
