import { type Language, languageOf, type Strings, stringsFor } from './strings'
import { useLive } from './store'

export type { Language, Strings } from './strings'

// 駕駛室文字的入口：語言字串本身在 state/strings，本檔只負責選哪一種，
// 以及把地區代碼譯成各音樂服務聽得懂的寫法。

/** 駕駛室語言：玩家在伴隨視窗選的，否則跟遊戲。 */
export function useLanguage(): Language {
  return languageOf(useLive((state) => state.chosenLanguage ?? state.gameLanguage))
}

/** 駕駛室文字，按其語言。 */
export function useText(): Strings {
  return stringsFor(useLanguage())
}

/**
 * Google 服務的語言標籤與地區代碼不一致的幾種（YouTube 與
 * YouTube Music 的 `hl`）；其餘地區取語言部分即可。
 */
const GOOGLE_LANGUAGES: Record<string, string> = {
  'en-GB': 'en-GB',
  'es-419': 'es-419',
  'fr-CA': 'fr-CA',
  'pt-PT': 'pt-PT',
  'zh-Hans-CN': 'zh-CN',
  'zh-Hant-TW': 'zh-TW',
  'sr-Latn-RS': 'sr-Latn',
  'nb-NO': 'no',
}

/**
 * 請 YouTube 與 YouTube Music 用甚麼語言回答（`de-DE` 用 `de`、
 * `pt-PT` 用 `pt-PT`、`zh-Hant-TW` 用 `zh-TW`）。
 * Apple Music 直接用地區代碼本身，不經這裏。
 */
export function googleLanguage(locale: string): string {
  return GOOGLE_LANGUAGES[locale] ?? locale.split('-')[0]
}
