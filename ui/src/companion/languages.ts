// 遊戲語言清單：名稱用各語言自己的寫法（Deutsch、Türkçe、日本語），
// 同一語言有兩個版本時以地區或文字系統區分，與遊戲語言選單一致。

/** [遊戲代碼, 本名]；順序不重要，顯示時按本名排序。 */
const OWN_NAME_ENTRIES: readonly (readonly [string, string])[] = [
  ['bg_bg', 'Български'],
  ['ca_es', 'Català'],
  ['cs_cz', 'Čeština'],
  ['da_dk', 'Dansk'],
  ['de_de', 'Deutsch'],
  ['el_gr', 'Ελληνικά'],
  ['en_gb', 'English (UK)'],
  ['en_us', 'English (US)'],
  ['es_es', 'Español (España)'],
  ['es_la', 'Español (Latinoamérica)'],
  ['et_ee', 'Eesti'],
  ['eu_es', 'Euskara'],
  ['fi_fi', 'Suomi'],
  ['fr_ca', 'Français (Canada)'],
  ['fr_fr', 'Français (France)'],
  ['gl_es', 'Galego'],
  ['hr_hr', 'Hrvatski'],
  ['hu_hu', 'Magyar'],
  ['it_it', 'Italiano'],
  ['ja_jp', '日本語'],
  ['ka_ge', 'ქართული'],
  ['ko_kr', '한국어'],
  ['lt_lt', 'Lietuvių'],
  ['lv_lv', 'Latviešu'],
  ['mk_mk', 'Македонски'],
  ['nl_nl', 'Nederlands'],
  ['no_no', 'Norsk'],
  ['pl_pl', 'Polski'],
  ['pl_si', 'Ślōnsko godka'],
  ['pt_br', 'Português (Brasil)'],
  ['pt_pt', 'Português (Portugal)'],
  ['ro_ro', 'Română'],
  ['ru_ru', 'Русский'],
  ['sk_sk', 'Slovenčina'],
  ['sl_sl', 'Slovenščina'],
  ['sr_sp', 'Srpski (latinica)'],
  ['sr_sr', 'Српски (ћирилица)'],
  ['sv_se', 'Svenska'],
  ['tr_tr', 'Türkçe'],
  ['uk_uk', 'Українська'],
  ['vi_vn', 'Tiếng Việt'],
  ['zh_cn', '简体中文'],
  ['zh_tw', '繁體中文'],
]

const OWN_NAMES: Record<string, string> = Object.fromEntries(OWN_NAME_ENTRIES)

/**
 * 少數代碼的 BCP 47 標籤，供 Intl.DisplayNames 以另一種語言稱呼它：
 * 一般只取語言部分；遊戲有兩個版本的才帶地區／文字系統，
 * 免得兩個版本被叫成同一個名字。
 */
const TAGS: Record<string, string> = {
  en_gb: 'en-GB',
  en_us: 'en-US',
  es_es: 'es-ES',
  es_la: 'es-419',
  fr_ca: 'fr-CA',
  fr_fr: 'fr-FR',
  no_no: 'nb',
  pl_si: 'szl',
  pt_br: 'pt-BR',
  pt_pt: 'pt-PT',
  sr_sp: 'sr-Latn',
  sr_sr: 'sr-Cyrl',
  zh_cn: 'zh-Hans',
  zh_tw: 'zh-Hant',
}

/** 全部遊戲語言代碼，按本名字母序（拉丁字母在前）。 */
export function gameLanguages(): string[] {
  return Object.keys(OWN_NAMES).sort((a, b) => OWN_NAMES[a].localeCompare(OWN_NAMES[b], 'en'))
}

/** 語言的本名（de_de → Deutsch）；不認識的代碼原樣回傳。 */
export function ownName(code: string): string {
  return OWN_NAMES[code] ?? code
}

/**
 * 以 locale 的語言稱呼 code（如 de_de 在 tr-TR 是 Almanca）。
 * 該語言沒有這個名字、或名字與本名相同時回傳 null，介面便不重複顯示。
 */
export function nameIn(code: string, locale: string): string | null {
  const tag = TAGS[code] ?? code.slice(0, 2)
  try {
    const display = new Intl.DisplayNames([locale], {
      type: 'language',
      languageDisplay: 'dialect',
    })
    const name = display.of(tag)
    if (!name || name === tag || name === OWN_NAMES[code]) return null
    return name.charAt(0).toLocaleUpperCase(locale) + name.slice(1)
  } catch {
    return null
  }
}
