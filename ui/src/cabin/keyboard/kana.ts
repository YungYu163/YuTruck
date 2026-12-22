/**
 * 日文以羅馬字輸入、邊打邊轉平假名，如 iOS Romaji 鍵盤（不含漢字：
 * 需要辭典）。未成假名的羅馬字原樣留著（先 k、再 ka 成 か）；雙子音
 * 成小促音（kk 成 っk），子音前的 n 或 nn 成 ん，- 是長音符。地圖搜尋
 * 以平假名找片假名地名（maps/places.ts 兩者同等摺疊），pari 找得到パリ。
 */

const VOWELS = 'aiueo'

/** 每個羅馬字的假名，按子音分行（每行五個母音次序）。 */
const ROWS: Record<string, string> = {
  '': 'あいうえお',
  k: 'かきくけこ',
  g: 'がぎぐげご',
  s: 'さしすせそ',
  z: 'ざじずぜぞ',
  t: 'たちつてと',
  d: 'だぢづでど',
  n: 'なにぬねの',
  h: 'はひふへほ',
  b: 'ばびぶべぼ',
  p: 'ぱぴぷぺぽ',
  m: 'まみむめも',
  r: 'らりるれろ',
  x: 'ぁぃぅぇぉ',
  l: 'ぁぃぅぇぉ',
}

/** 不合行規律的個別對照（拗音例外、促音、撥音、外來語音等）。 */
const SPECIALS: Record<string, string> = {
  ya: 'や',
  yu: 'ゆ',
  yo: 'よ',
  wa: 'わ',
  wo: 'を',
  shi: 'し',
  chi: 'ち',
  tsu: 'つ',
  fu: 'ふ',
  ji: 'じ',
  xtsu: 'っ',
  ltu: 'っ',
  xtu: 'っ',
  xya: 'ゃ',
  xyu: 'ゅ',
  xyo: 'ょ',
  nn: 'ん',
  "n'": 'ん',
  '-': 'ー',
  fa: 'ふぁ',
  fi: 'ふぃ',
  fe: 'ふぇ',
  fo: 'ふぉ',
  va: 'ゔぁ',
  vi: 'ゔぃ',
  vu: 'ゔ',
  ve: 'ゔぇ',
  vo: 'ゔぉ',
  ti: 'てぃ',
  di: 'でぃ',
  je: 'じぇ',
  she: 'しぇ',
  che: 'ちぇ',
}

/** 拗音的小假名（きゃ、しゃ、ちゃ、じゃ……）。 */
const SMALL = { a: 'ゃ', u: 'ゅ', o: 'ょ' } as const

/** 拗音的開頭羅馬字與其本行假名。 */
const CONTRACTED: Record<string, string> = {
  ky: 'き',
  gy: 'ぎ',
  sy: 'し',
  sh: 'し',
  zy: 'じ',
  j: 'じ',
  jy: 'じ',
  ty: 'ち',
  ch: 'ち',
  cy: 'ち',
  dy: 'ぢ',
  ny: 'に',
  hy: 'ひ',
  by: 'び',
  py: 'ぴ',
  my: 'み',
  ry: 'り',
}

/** 組裝完整對照表：個別對照優先，其次逐行、最後拗音，皆不覆蓋已有項目。 */
function buildTable(): Record<string, string> {
  const table: Record<string, string> = { ...SPECIALS }
  for (const [consonant, kana] of Object.entries(ROWS)) {
    for (let i = 0; i < 5; i++) table[consonant + VOWELS[i]] ??= kana[i]
  }
  for (const [romaji, kana] of Object.entries(CONTRACTED)) {
    for (const [vowel, small] of Object.entries(SMALL)) table[romaji + vowel] ??= kana + small
  }
  return table
}

const TABLE = buildTable()
const LONGEST = Math.max(...Object.keys(TABLE).map((romaji) => romaji.length))

// 雙子音（n 除外）成小促音；n 在子音前（y 與另一個 n 除外，後者等 nn）成撥音。
const DOUBLED = /[bcdfghjklmpqrstvwxyz]/
const AFTER_N = /[bcdfghjklmpqrstvwxz]/

/** 在 rest 開頭找最長的羅馬字對照；找到回傳 [假名, 消耗長度]，否則 null。 */
function longestMatch(rest: string): [string, number] | null {
  for (let length = Math.min(LONGEST, rest.length); length > 0; length--) {
    const kana = TABLE[rest.slice(0, length)]
    if (kana) return [kana, length]
  }
  return null
}

/** 羅馬字盡量轉假名；剩下的（等母音的子音）原樣留著。 */
function toKana(romaji: string): string {
  let out = ''
  let rest = romaji
  while (rest) {
    if (rest.length > 1 && rest[0] === rest[1] && DOUBLED.test(rest[0])) {
      out += 'っ'
      rest = rest.slice(1)
      continue
    }
    if (rest.length > 1 && rest[0] === 'n' && AFTER_N.test(rest[1])) {
      out += 'ん'
      rest = rest.slice(1)
      continue
    }
    const match = longestMatch(rest)
    if (!match) {
      // 等更多字母（子音、sh、ts），或無假名以此開頭：原樣留著。
      return out + rest
    }
    out += match[0]
    rest = rest.slice(match[1])
  }
  return out
}

/** 打入 char 後的文字：末尾的羅馬字（小寫字母、' 與 -）轉成假名。 */
export function kanaTyped(text: string, char: string): string {
  const typed = text + char
  const romaji = /[a-z'-]+$/.exec(typed)?.[0] ?? ''
  return romaji ? typed.slice(0, typed.length - romaji.length) + toKana(romaji) : typed
}
