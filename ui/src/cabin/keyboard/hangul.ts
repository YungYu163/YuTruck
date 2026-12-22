/**
 * 韓文逐字母輸入（兩式鍵盤的 jamo），邊打邊拼成音節，如 iOS 韓文鍵盤：
 * 子音加母音成一音節，其後子音收尾（或與尾音合併：ㄹ+ㄱ 是 ㄺ），
 * 收尾音節之後再來母音，尾音會移到下一音節開頭（갑 + ㅏ 是 가바）。
 * 刪除逐字母退，不整音節刪。
 */

// 初聲（開頭子音）、中聲（母音）、終聲（尾音，Unicode 次序、無尾音在最前）。
const INITIALS = 'ㄱㄲㄴㄷㄸㄹㅁㅂㅃㅅㅆㅇㅈㅉㅊㅋㅌㅍㅎ'
const MEDIALS = 'ㅏㅐㅑㅒㅓㅔㅕㅖㅗㅘㅙㅚㅛㅜㅝㅞㅟㅠㅡㅢㅣ'
const FINALS = ['', ...'ㄱㄲㄳㄴㄵㄶㄷㄹㄺㄻㄼㄽㄾㄿㅀㅁㅂㅄㅅㅆㅇㅈㅊㅋㅌㅍㅎ']

/** 兩個母音合成一個（ㅗ+ㅏ 是 ㅘ）。 */
const VOWEL_PAIRS: Record<string, string> = {
  ㅗㅏ: 'ㅘ',
  ㅗㅐ: 'ㅙ',
  ㅗㅣ: 'ㅚ',
  ㅜㅓ: 'ㅝ',
  ㅜㅔ: 'ㅞ',
  ㅜㅣ: 'ㅟ',
  ㅡㅣ: 'ㅢ',
}

/** 兩個尾音子音合成一個（ㄹ+ㄱ 是 ㄺ）。 */
const FINAL_PAIRS: Record<string, string> = {
  ㄱㅅ: 'ㄳ',
  ㄴㅈ: 'ㄵ',
  ㄴㅎ: 'ㄶ',
  ㄹㄱ: 'ㄺ',
  ㄹㅁ: 'ㄻ',
  ㄹㅂ: 'ㄼ',
  ㄹㅅ: 'ㄽ',
  ㄹㅌ: 'ㄾ',
  ㄹㅍ: 'ㄿ',
  ㄹㅎ: 'ㅀ',
  ㅂㅅ: 'ㅄ',
}

/** 把「二合一」表反轉成「一拆二」表，刪除時逐字母退用。 */
function reversed(pairs: Record<string, string>): Record<string, [string, string]> {
  return Object.fromEntries(Object.entries(pairs).map(([two, one]) => [one, [...two] as [string, string]]))
}

const VOWEL_PARTS = reversed(VOWEL_PAIRS)
const FINAL_PARTS = reversed(FINAL_PAIRS)

// Hangul 音節區的起訖碼點；每音節 = 初聲 * 588 + 中聲 * 28 + 終聲。
const FIRST = 0xac00
const LAST = 0xd7a3
const PER_INITIAL = 588
const PER_MEDIAL = 28

interface SyllableParts {
  initial: number
  medial: number
  final: number
}

/** 把一個音節字拆成初／中／終三部分序號；不是音節字回傳 null。 */
function decompose(char: string): SyllableParts | null {
  const code = char.codePointAt(0) ?? 0
  if (code < FIRST || code > LAST) return null
  const offset = code - FIRST
  return {
    initial: Math.floor(offset / PER_INITIAL),
    medial: Math.floor((offset % PER_INITIAL) / PER_MEDIAL),
    final: offset % PER_MEDIAL,
  }
}

/** 由三部分序號拼回音節字。 */
function compose({ initial, medial, final }: SyllableParts): string {
  return String.fromCodePoint(FIRST + initial * PER_INITIAL + medial * PER_MEDIAL + final)
}

/** 打子音：能收尾或併尾就併入上一音節，否則原樣加上。 */
function typedConsonant(text: string, before: string, open: SyllableParts | null, char: string): string {
  const final = FINALS.indexOf(char)
  if (open && final > 0) {
    if (open.final === 0) return before + compose({ ...open, final })
    const pair = FINAL_PAIRS[FINALS[open.final] + char]
    if (pair) return before + compose({ ...open, final: FINALS.indexOf(pair) })
  }
  return text + char
}

/** 打母音：接孤子音成音節、與前母音合併、或把上一音節尾音移過來開新音節。 */
function typedVowel(
  text: string,
  before: string,
  last: string,
  open: SyllableParts | null,
  char: string,
  vowel: number,
): string {
  const initial = INITIALS.indexOf(last)
  if (last && initial >= 0) return before + compose({ initial, medial: vowel, final: 0 })
  if (open && open.final === 0) {
    const pair = VOWEL_PAIRS[MEDIALS[open.medial] + char]
    if (pair) return before + compose({ ...open, medial: MEDIALS.indexOf(pair) })
  }
  if (open && open.final > 0) {
    // 尾音（或複合尾音的第二個）移到下一音節開頭，複合尾音的第一個留下。
    const parts = FINAL_PARTS[FINALS[open.final]]
    const kept = parts ? FINALS.indexOf(parts[0]) : 0
    const moved = parts ? parts[1] : FINALS[open.final]
    const next = INITIALS.indexOf(moved)
    if (next >= 0) {
      return before + compose({ ...open, final: kept }) + compose({ initial: next, medial: vowel, final: 0 })
    }
  }
  const pair = VOWEL_PAIRS[last + char]
  return pair ? before + pair : text + char
}

/** 打入字母 char 後的文字（jamo；其他字原樣加上）。 */
export function hangulTyped(text: string, char: string): string {
  const before = text.slice(0, -1)
  const last = text.slice(-1)
  const open = decompose(last)
  const vowel = MEDIALS.indexOf(char)
  return vowel < 0 ? typedConsonant(text, before, open, char) : typedVowel(text, before, last, open, char, vowel)
}

/** 刪除後的文字：音節逐字母退（尾音、複合尾音的第二個、母音），
 * 其他字刪最後一個字；空文字回傳 null。 */
export function hangulDeleted(text: string): string | null {
  if (!text) return null
  const before = text.slice(0, -1)
  const last = text.slice(-1)
  const open = decompose(last)
  if (!open) {
    const parts = VOWEL_PARTS[last]
    return parts ? before + parts[0] : before
  }
  if (open.final > 0) {
    const parts = FINAL_PARTS[FINALS[open.final]]
    return before + compose({ ...open, final: parts ? FINALS.indexOf(parts[0]) : 0 })
  }
  const parts = VOWEL_PARTS[MEDIALS[open.medial]]
  if (parts) return before + compose({ ...open, medial: MEDIALS.indexOf(parts[0]) })
  return before + INITIALS[open.initial]
}
