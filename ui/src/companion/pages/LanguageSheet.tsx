import { useMemo, useState } from 'react'
import { useWords } from '../room/room'
import { fill } from '../onboarding/words'
import { gameLanguages, nameIn, ownName } from '../languages'
import type { SettingsState } from '../useSettings'
import type { CompanionWords } from './words'
import './LanguageSheet.css'

/**
 * YestPlay 語言選擇（companion 重寫第一頁，2026-12-21）。
 *
 * 一個設定、一個決定：玩家在這裡選的語言同時用於駕駛室螢幕與伴隨程式，
 * 選完即生效並保存，彈窗隨即關閉；「自動」代表跟隨遊戲語言。
 * 43 種語言以各自母語名稱列出，下方附目前介面語言的譯名，方便對照；
 * 搜尋框可按母語名、譯名或語言代碼即時篩選，目前選用的語言置頂提示。
 */

type Choice = {
  /** null 代表自動（跟隨遊戲）。 */
  code: string | null
  title: string
  detail?: string
  searchText: string
}

/** 搜尋比對前統一格式：小寫、去重音符號，讓 deutsch／espanol 這類輸入也能命中。 */
function fold(text: string): string {
  return text
    .normalize('NFD')
    .replace(/[̀-ͯ]/g, '')
    .toLocaleLowerCase()
    .trim()
}

export function LanguageSheet({
  cw,
  settings: state,
  game,
  close,
}: {
  cw: CompanionWords
  settings: SettingsState
  /** 「自動」實際代表的語言：遊戲語言（遊戲未啟動過則為 Windows 語言）。 */
  game: string
  close(): void
}) {
  const words = useWords()
  const w = cw.setup
  const { settings, update } = state
  const [query, setQuery] = useState('')

  const choices = useMemo<Choice[]>(() => {
    const automatic: Choice = {
      code: null,
      title: w.languageAutomatic,
      detail: fill(w.languageAutomaticDetail, { name: ownName(game) }),
      searchText: fold(`${w.languageAutomatic} ${ownName(game)} auto`),
    }
    const languages = gameLanguages().map((code) => {
      const own = ownName(code)
      const translated = nameIn(code, words.locale) ?? undefined
      return {
        code,
        title: own,
        detail: translated,
        searchText: fold(`${own} ${translated ?? ''} ${code.replace('_', '-')}`),
      }
    })
    return [automatic, ...languages]
  }, [game, w, words.locale])

  if (!settings) return null

  const needle = fold(query)
  const visible = needle ? choices.filter((choice) => choice.searchText.includes(needle)) : choices
  const current = choices.find((choice) => choice.code === settings.language)

  const choose = (language: string | null) => {
    if (language !== settings.language) void update({ ...settings, language })
    close()
  }

  return (
    <div className="cp-veil" onClick={close}>
      <section
        className="cp-sheet cp-lang-sheet"
        role="dialog"
        aria-modal="true"
        aria-label={w.language}
        onClick={(event) => event.stopPropagation()}
        onKeyDown={(event) => {
          if (event.key === 'Escape') close()
        }}
      >
        <header className="cp-lang-head">
          <span className="cp-lang-badge" aria-hidden="true">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round">
              <circle cx="12" cy="12" r="9" />
              <path d="M3 12h18M12 3c2.7 2.6 4 5.7 4 9s-1.3 6.4-4 9c-2.7-2.6-4-5.7-4-9s1.3-6.4 4-9Z" />
            </svg>
          </span>
          <div>
            <h2>{w.language}</h2>
            <p>{w.languageNote}</p>
          </div>
        </header>

        {current && (
          <p className="cp-lang-current">
            <span aria-hidden="true">✓</span> {current.title}
            {current.detail ? <small>{current.detail}</small> : null}
          </p>
        )}

        <label className="cp-lang-search">
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" aria-hidden="true">
            <circle cx="11" cy="11" r="7" />
            <path d="m20 20-3.8-3.8" />
          </svg>
          <input
            type="search"
            value={query}
            autoFocus
            placeholder="繁體中文 / English / Deutsch…"
            aria-label={w.language}
            onChange={(event) => setQuery(event.target.value)}
          />
          {query && (
            <button type="button" aria-label="✕" onClick={() => setQuery('')}>
              ✕
            </button>
          )}
        </label>

        <div className="cp-lang-list" role="listbox" aria-label={w.language}>
          {visible.map((choice) => {
            const selected = choice.code === settings.language
            return (
              <button
                key={choice.code ?? 'automatic'}
                type="button"
                role="option"
                aria-selected={selected}
                className="cp-lang-row"
                data-selected={selected || undefined}
                onClick={() => choose(choice.code)}
              >
                <span className="cp-lang-row-text">
                  <b>{choice.title}</b>
                  {choice.detail && <small>{choice.detail}</small>}
                </span>
                {selected && (
                  <svg
                    className="cp-lang-check"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="2.6"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                    aria-hidden="true"
                  >
                    <path d="M5 12.5l4.5 4.5L19 7.5" />
                  </svg>
                )}
              </button>
            )
          })}
          {visible.length === 0 && <p className="cp-lang-empty">—</p>}
        </div>

        <div className="cp-sheet-actions">
          <button type="button" className="cp-lang-done" onClick={close}>
            {words.launch.done}
          </button>
        </div>
      </section>
    </div>
  )
}
