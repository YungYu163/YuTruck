import type { Language as CabinLanguage } from '../state/strings'
import { hangulDeleted, hangulTyped } from './hangul'
import { kanaTyped } from './kana'

/**
 * 鍵盤的按鍵，如 iPhone：遊戲每種語言有自己的字母排法（德文 QWERTZ、
 * 法文 AZERTY、俄文 ЙЦУКЕН、韓文兩式……），數字與符號層各鍵盤相同。
 * 字母以小寫書寫；shift 按該語言規律變大寫（土耳其文 i 與 ı 是 İ 與 I），
 * 無大寫的文字則換另一組字母（格魯吉亞文、韓文雙子音）。韓文字母邊打
 * 邊拼音節，日文以羅馬字輸入邊打邊轉假名（如 iOS Romaji 鍵盤，不含漢字）；
 * 中文打拼音字母，候選列選漢字（pinyin.ts，繁簡分列），越南文打拉丁
 * 字母（無 Telex 聲調）。
 */

/** 一套鍵盤，以其字母命名。 */
export type Language =
  | 'en'
  | 'tr'
  | 'de'
  | 'fr'
  | 'es'
  | 'ca'
  | 'da'
  | 'no'
  | 'sv'
  | 'et'
  | 'cs'
  | 'hu'
  | 'hr'
  | 'sl'
  | 'el'
  | 'ru'
  | 'uk'
  | 'bg'
  | 'mk'
  | 'sr'
  | 'ka'
  | 'ja'
  | 'ko'
  | 'zh_cn'
  | 'zh_tw'

interface Letters {
  rows: readonly [string, string, string]
  /** shift 的字母（不是大寫時）：逐鍵對應。 */
  shifted?: readonly [string, string, string]
  /** 按此語言規律變大寫的 locale。 */
  locale: string
  /** 打一字母對文字的作用（不是直接加上時）：韓文拼字、羅馬字轉假名。 */
  typed?: (text: string, char: string) => string
  /** 刪除的作用（不是刪最後一字時）：韓文逐字母退（null 表示照常）。 */
  deleted?: (text: string) => string | null
}

const QWERTY = ['qwertyuiop', 'asdfghjkl', 'zxcvbnm'] as const
const QWERTZ = ['qwertzuiop', 'asdfghjkl', 'yxcvbnm'] as const

const KEYBOARDS: Record<Language, Letters> = {
  en: { rows: QWERTY, locale: 'en-GB' },
  tr: { rows: ['qwertyuıopğü', 'asdfghjklşi', 'zxcvbnmöç'], locale: 'tr-TR' },
  de: { rows: ['qwertzuiopü', 'asdfghjklöä', 'yxcvbnm'], locale: 'de-DE' },
  fr: { rows: ['azertyuiop', 'qsdfghjklm', 'wxcvbn'], locale: 'fr-FR' },
  es: { rows: ['qwertyuiop', 'asdfghjklñ', 'zxcvbnm'], locale: 'es-ES' },
  ca: { rows: ['qwertyuiop', 'asdfghjklç', 'zxcvbnm'], locale: 'ca-ES' },
  da: { rows: ['qwertyuiopå', 'asdfghjklæø', 'zxcvbnm'], locale: 'da-DK' },
  no: { rows: ['qwertyuiopå', 'asdfghjkløæ', 'zxcvbnm'], locale: 'nb-NO' },
  sv: { rows: ['qwertyuiopå', 'asdfghjklöä', 'zxcvbnm'], locale: 'sv-SE' },
  et: { rows: ['qwertyuiopüõ', 'asdfghjklöä', 'zxcvbnm'], locale: 'et-EE' },
  cs: { rows: QWERTZ, locale: 'cs-CZ' },
  hu: { rows: ['qwertzuiopőú', 'asdfghjkléáű', 'yxcvbnmöüó'], locale: 'hu-HU' },
  hr: { rows: ['qwertzuiopšđ', 'asdfghjklčćž', 'yxcvbnm'], locale: 'hr-HR' },
  sl: { rows: ['qwertzuiopš', 'asdfghjklčž', 'yxcvbnm'], locale: 'sl-SI' },
  el: { rows: ['ςερτυθιοπ', 'ασδφγηξκλ', 'ζχψωβνμ'], locale: 'el-GR' },
  ru: { rows: ['йцукенгшщзхъ', 'фывапролджэ', 'ячсмитьбюё'], locale: 'ru-RU' },
  uk: { rows: ['йцукенгшщзхї', 'фівапролджє', 'ячсмитьбюґ'], locale: 'uk-UA' },
  bg: { rows: ['явертъуиопшщ', 'асдфгхйклю', 'зьцжбнмч'], locale: 'bg-BG' },
  mk: { rows: ['љњертѕуиопшѓ', 'асдфгхјклчќ', 'зџцвбнмж'], locale: 'mk-MK' },
  sr: { rows: ['љњертзуиопшђ', 'асдфгхјклчћж', 'џцвбнм'], locale: 'sr-Cyrl-RS' },
  ka: {
    rows: ['ქწერტყუიოპ', 'ასდფგჰჯკლ', 'ზხცვბნმ'],
    shifted: ['ქჭეღთყუიოპ', 'აშდფგჰჟკლ', 'ძხჩვბნმ'],
    locale: 'ka-GE',
  },
  ja: { rows: QWERTY, locale: 'ja-JP', typed: kanaTyped },
  ko: {
    rows: ['ㅂㅈㄷㄱㅅㅛㅕㅑㅐㅔ', 'ㅁㄴㅇㄹㅎㅗㅓㅏㅣ', 'ㅋㅌㅊㅍㅠㅜㅡ'],
    shifted: ['ㅃㅉㄸㄲㅆㅛㅕㅑㅒㅖ', 'ㅁㄴㅇㄹㅎㅗㅓㅏㅣ', 'ㅋㅌㅊㅍㅠㅜㅡ'],
    locale: 'ko-KR',
    typed: hangulTyped,
    deleted: hangulDeleted,
  },
  // 中文拼音：QWERTY 打拼音，候選列選字（editing.ts 的 compose）。
  zh_cn: { rows: QWERTY, locale: 'zh-CN' },
  zh_tw: { rows: QWERTY, locale: 'zh-TW' },
}

/** 遊戲每種語言用的鍵盤（以語言代碼查，或一語言兩種時以完整代碼查）。 */
const BY_LANGUAGE: Record<string, Language> = {
  tr: 'tr',
  de: 'de',
  fr_fr: 'fr',
  es: 'es',
  gl: 'es',
  eu: 'es',
  ca: 'ca',
  da: 'da',
  no: 'no',
  sv: 'sv',
  fi: 'sv',
  et: 'et',
  cs: 'cs',
  sk: 'cs',
  hu: 'hu',
  hr: 'hr',
  sr_sp: 'hr',
  sl: 'sl',
  el: 'el',
  ru: 'ru',
  uk: 'uk',
  bg: 'bg',
  mk: 'mk',
  sr_sr: 'sr',
  ka: 'ka',
  ja: 'ja',
  ko: 'ko',
  zh_cn: 'zh_cn',
  zh_tw: 'zh_tw',
}

/** 駕駛室語言（遊戲代碼，如 de_de）用的鍵盤：其自有鍵盤，或 QWERTY
 * （英文、意大利文、荷蘭文、葡萄牙文、波蘭文、羅馬尼亞文、波羅的海
 * 語言、加拿大法文、越南文）。 */
export function keyboardLanguage(language: CabinLanguage): Language {
  return BY_LANGUAGE[language] ?? BY_LANGUAGE[language.slice(0, 2)] ?? 'en'
}

/** 是否中文拼音鍵盤（簡體或繁體）。 */
export function isChinese(language: Language): boolean {
  return language === 'zh_cn' || language === 'zh_tw'
}

/** 顯示哪一組按鍵。 */
export type Layer = 'letters' | 'numbers' | 'symbols'

/** Enter 鍵表明的作用：搜尋所打的、前往該處、或單純完成。 */
export type ReturnKind = 'search' | 'go' | 'done'

export type Key =
  | { kind: 'char'; char: string }
  /** 中文候選列選的字或詞：上字並消耗其拼音（pinyin.ts）。 */
  | { kind: 'candidate'; text: string; consumed: number }
  | { kind: 'shift' }
  | { kind: 'delete' }
  /** 123、#+= 或 ABC：換另一層。 */
  | { kind: 'layer'; to: Layer }
  /** 另一套鍵盤的字母：該語言自有與英文之間切換。 */
  | { kind: 'globe' }
  | { kind: 'space' }
  | { kind: 'return' }
  /** 收起鍵盤。 */
  | { kind: 'hide' }

const NUMBERS = ['1234567890', '-/:;()€&@"', ".,?!'"]
const SYMBOLS = ['[]{}#%^*+=', '_\\|~<>$£¥•', ".,?!'"]

/** 一行字串拆成逐字按鍵。 */
function charKeys(row: string): Key[] {
  return Array.from(row, (char) => ({ kind: 'char', char }))
}

/** 一層的三行字元（字母層取該語言排法，其餘取共用數字／符號表）。 */
function layerRows(language: Language, layer: Layer): readonly string[] {
  if (layer === 'letters') return KEYBOARDS[language].rows
  return layer === 'numbers' ? NUMBERS : SYMBOLS
}

/** 第三行左邊的鍵：字母層是 shift，其餘層是另一符號層。 */
function thirdRowLeft(layer: Layer): Key {
  if (layer === 'letters') return { kind: 'shift' }
  return { kind: 'layer', to: layer === 'numbers' ? 'symbols' : 'numbers' }
}

/** 底行：換層鍵、（有另一套鍵盤可去時）地球鍵、空格、收起、Enter。 */
function bottomRow(layer: Layer, globe: boolean): Key[] {
  const switcher: Key = layer === 'letters' ? { kind: 'layer', to: 'numbers' } : { kind: 'layer', to: 'letters' }
  const row: Key[] = [switcher]
  if (globe) row.push({ kind: 'globe' })
  row.push({ kind: 'space' }, { kind: 'hide' }, { kind: 'return' })
  return row
}

/** 一層的按鍵、逐行：三行字元，之後底行（地球鍵只在有另一套鍵盤可去時出現）。 */
export function keyRows(language: Language, layer: Layer, globe = language !== 'en'): Key[][] {
  const [top, middle, bottom] = layerRows(language, layer).map(charKeys)
  return [top, middle, [thirdRowLeft(layer), ...bottom, { kind: 'delete' }], bottomRow(layer, globe)]
}

/** shift 專屬字母表中與 char 同位置的字母；無專屬表或找不到回傳 undefined。 */
function shiftedChar(board: Letters, char: string): string | undefined {
  if (!board.shifted) return undefined
  for (let row = 0; row < 3; row++) {
    const at = Array.from(board.rows[row]).indexOf(char)
    if (at >= 0) return Array.from(board.shifted[row])[at]
  }
  return undefined
}

/** shift 按下時的一字母，按其鍵盤：專屬 shift 字母，或按語言規律的大寫。 */
export function capital(char: string, language: Language): string {
  const board = KEYBOARDS[language]
  return shiftedChar(board, char) ?? char.toLocaleUpperCase(board.locale)
}

/** 地球鍵去的另一套鍵盤：自有鍵盤去英文，英文回自有鍵盤。 */
export function otherLanguage(language: Language, own: Language): Language {
  return language === own ? 'en' : own
}

/** 在 language 鍵盤打入 char 後的文字。 */
export function typedWith(language: Language, text: string, char: string): string {
  const typed = KEYBOARDS[language].typed
  return typed ? typed(text, char) : text + char
}

/** 在 language 鍵盤按刪除後的文字；刪除即刪最後一字時回傳 null。 */
export function deletedWith(language: Language, text: string): string | null {
  return KEYBOARDS[language].deleted?.(text) ?? null
}
