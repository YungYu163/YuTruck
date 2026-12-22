import type { MapStage } from '../../useHostStatus'
import type { KeyPreset } from '../../useSettings'

/**
 * 首次設定流程的文案，涵蓋遊戲的 43 種語言（用遊戲自己的代碼：封存檔內的
 * `locale/<code>`）。它跟駕駛室一樣說遊戲的語言；遊戲從未啟動過時用 Windows
 * 的語言（[`languageOf`]）；遊戲沒有的語言用英文。流程中提到遊戲內的事物時
 * （模組管理員、進階 SDK 功能的提問、確定按鈕），用遊戲在該語言的原有字眼，
 * 取自遊戲的 `localization.sui`（`mod_browser_t`、`sdk_warning`、`ok`）。
 *
 * 英文與土耳其文以外的譯文尚未經母語者審閱。
 */

/** 一則說明：開頭粗體，其餘接續。亦用作螢幕橫幅：標題加一行。 */
export interface Note {
  title: string
  text: string
}

/** 按該語言複數類別寫的數量文案（`{n}` 為數量）；`other` 必定存在。 */
export type Plural = Partial<Record<Intl.LDMLPluralRule, string>> & { other: string }

export interface Words {
  /** BCP 47 代碼：複數規則、數字、列表與 `lang`（全大寫文字跟隨該語言規則）。 */
  locale: string
  back: string
  continue: string
  welcome: {
    title: string
    sub: string
    start: string
  }
  /** 一個遊戲安裝的一行摘要：「版本 1.61.1.9 · Steam · 34 個 DLC」。 */
  summary: {
    /** `{version}` */
    version: string
    versionUnknown: string
    steam: string
    installed: string
    chosen: string
    dlcs: Plural
  }
  game: {
    title: string
    /** 兩款遊戲都找到時。 */
    titleBoth: string
    titleMissing: string
    found: string
    /** 兩款遊戲都找到（逐款設定）。 */
    foundBoth: string
    foundMany: string
    missing: string
    chooseAnother: string
    chooseFolder: string
    /** Windows 資料夾選擇器的標題。 */
    picker: string
    /** 尚未有遊戲時的橫幅（標題用 `titleMissing`）。 */
    bannerMissing: string
    notTheGame: string
    gameGone: string
    closeToGoOn: Note
  }
  check: {
    looking: string
    lookingSub: string
    /** Banners. */
    checking: string
    checked: string
    notYet: string
    title: string
    titleNotYet: string
    cantInstall: string
    version: string
    unknown: string
    dlcs: string
    mapDlcs: string
    noMapDlcs: string
    untested: string
    /** 遊戲內有另一款車機應用（YMN One）佔用貨車 GPS 螢幕：須移除。 */
    otherCarPlay: { title: string; text: string }
    trucks: string
    truckNotYet: string
    /** 貨車清單之下：為何只有這些（YestPlay 只在現實中有車機的貨車上顯示）。 */
    otherTrucks: string
    notInMods: string
    notInGame: string
    /** 名稱帶有文字的貨車；其餘只有名稱。 */
    scania7: string
    scaniaSmartDash: string
    /** 平板一行：任何貨車都可用 YestPlay 平板（儀表板飾物，名稱見遊戲商店）。 */
    anyTruckTablet: string
    profiles: string
    profileCount: Plural
    noProfiles: string
    noProfilesDetail: string
    baseMap: string
    /** `{map}` with `{mods}` */
    withMods: string
    unreadable: Plural
    mapNote: string
  }
  install: {
    title: string
    titleDone: string
    sub: string
    install: string
    tryAgain: string
    asAdministrator: string
    plugin: string
    pluginDetail: string
    banners: {
      /** 其一行是外掛程式名稱（`plugin`）。 */
      installing: { title: string }
      done: Note
      permission: Note
      inUse: Note
      failed: Note
      /** 其一行是外掛程式的用途（`pluginDetail`）。 */
      ready: { title: string }
    }
    closeToInstall: Note
    inUse: Note
    needsAdministrator: Note
    declined: Note
    pluginFailed: string
    modFailed: string
    noPlugin: string
    noDocuments: string
  }
  /** 安裝前的一步：地圖是否加速準備（用盡處理器執行緒、最多 80% 記憶體），
   * 以及表示已閱讀本頁的勾選框。 */
  speed: {
    title: string
    sub: string
    confirm: string
  }
  map: {
    title: string
    titleReady: string
    sub: string
    banners: {
      /** 其一行是百分比。 */
      building: string
      ready: Note
      waiting: Note
      failed: Note
      getting: string
    }
    waiting: Note
    /** 地圖製作各階段的文案：進行中（`now`）與完成後（`done`）。 */
    stages: Record<MapStage, { now: string; done: string }>
  }
  controls: {
    title: string
    sub: string
    keys: Record<KeyPreset, string>
    /** 按鍵本身的標籤，按該語言鍵盤的寫法。 */
    alt: string
    ctrl: string
  }
  accounts: {
    title: string
    sub: string
    signIn: string
    signOut: string
    signedIn: string
    notSignedIn: string
    finishInWindow: string
    notNow: string
    signingIn: Note
  }
  /** Spotify 登入步驟（按鈕與狀態共用 `accounts`）。 */
  spotify: {
    title: string
    sub: string
    finishInWindow: string
    signingIn: Note
  }
  /** Apple Music 登入步驟，同 Spotify。 */
  appleMusic: {
    title: string
    sub: string
    finishInWindow: string
    signingIn: Note
  }
  launch: {
    title: string
    done: string
    steps: [Note, Note, Note]
  }
}

const WORDS: Record<string, Words> = Object.fromEntries(
  Object.entries(import.meta.glob<Words>('./[a-z][a-z]_[a-z][a-z].ts', { eager: true, import: 'words' })).map(
    ([path, words]) => [path.slice(2, -3), words],
  ),
)

/** Windows 顯示語言（BCP 47）對應的遊戲語言代碼：以地區或文字系統決定
 * 用哪個變體，跟遊戲的分法一致。 */
const BY_LANGUAGE: Record<string, string | ((tag: string) => string)> = {
  bg: 'bg_bg',
  ca: 'ca_es',
  cs: 'cs_cz',
  da: 'da_dk',
  de: 'de_de',
  el: 'el_gr',
  en: (tag) => (/-(us|ph|um|as|gu|pr|vi)\b/i.test(tag) || tag.toLowerCase() === 'en' ? 'en_us' : 'en_gb'),
  es: (tag) => (/-(es|ad)\b/i.test(tag) || tag.toLowerCase() === 'es' ? 'es_es' : 'es_la'),
  et: 'et_ee',
  eu: 'eu_es',
  fi: 'fi_fi',
  fr: (tag) => (/-ca\b/i.test(tag) ? 'fr_ca' : 'fr_fr'),
  gl: 'gl_es',
  hr: 'hr_hr',
  hu: 'hu_hu',
  it: 'it_it',
  ja: 'ja_jp',
  ka: 'ka_ge',
  ko: 'ko_kr',
  lt: 'lt_lt',
  lv: 'lv_lv',
  mk: 'mk_mk',
  nl: 'nl_nl',
  nb: 'no_no',
  nn: 'no_no',
  no: 'no_no',
  pl: 'pl_pl',
  szl: 'pl_si',
  pt: (tag) => (/-br\b/i.test(tag) ? 'pt_br' : 'pt_pt'),
  ro: 'ro_ro',
  ru: 'ru_ru',
  sk: 'sk_sk',
  sl: 'sl_sl',
  // 遊戲的 `sr_sp` 是拉丁字母塞爾維亞文，`sr_sr` 是西里爾字母（Windows 對塞爾維亞文的預設）。
  sr: (tag) => (/-latn\b/i.test(tag) ? 'sr_sp' : 'sr_sr'),
  sv: 'sv_se',
  tr: 'tr_tr',
  uk: 'uk_uk',
  vi: 'vi_vn',
  zh: (tag) => (/-(hant|tw|hk|mo)\b/i.test(tag) ? 'zh_tw' : 'zh_cn'),
}

/** `tags`（Windows 語言，偏好次序由先到後）中第一個遊戲有的代碼；
 * 都沒有便用 `en_us`。 */
export function languageOf(tags: readonly string[]): string {
  for (const tag of tags) {
    const known = BY_LANGUAGE[tag.split('-')[0].toLowerCase()]
    const code = typeof known === 'function' ? known(tag) : known
    if (code && WORDS[code]) return code
  }
  return 'en_us'
}

/** YestPlay 在此使用的語言：玩家選定的（設定頁），或遊戲的（`game`，其
 * `config.cfg` 上次設定的），遊戲從未啟動時用 Windows 的。 */
export function chosenLanguage(chosen: string | null | undefined, game: string | null): string {
  if (chosen && WORDS[chosen]) return chosen
  return game ?? languageOf(navigator.languages)
}

/** 遊戲語言 `code` 的文案（沒有該語言便用英文）。 */
export function wordsFor(code: string): Words {
  return WORDS[code] ?? WORDS.en_us
}

/** 已有文案的語言清單。 */
export function languages(): string[] {
  return Object.keys(WORDS).sort()
}

/** 把 `template` 內的每個 `{name}` 填上數值。 */
export function fill(template: string, values: Record<string, string | number>): string {
  return template.replace(/\{(\w+)\}/g, (whole, name: string) => (name in values ? String(values[name]) : whole))
}

/** 以文字寫出數量，按該語言的複數規則。 */
export function count(words: Words, plural: Plural, n: number): string {
  const form = plural[new Intl.PluralRules(words.locale).select(n)] ?? plural.other
  return fill(form, { n: new Intl.NumberFormat(words.locale).format(n) })
}

/** 列表中的名稱，按該語言的寫法（「A、B 和 C」）。 */
export function list(words: Words, names: string[]): string {
  return new Intl.ListFormat(words.locale, { style: 'long', type: 'conjunction' }).format(names)
}

export function percent(words: Words, done: number): string {
  return new Intl.NumberFormat(words.locale, { style: 'percent' }).format(done)
}
