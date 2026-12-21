import { useEffect, useState } from 'react'
import { onMapChange, useMapData } from './mapData'
import { metresBetween } from './projection'

/**
 * 可導航前往的地點（地圖搜尋與目的地）：地圖匯出的全部地點與城市，
 * 各自帶著遊戲 GPS 認定的地圖節點。
 */

const KIND_LIST = [
  'fuel',
  'service',
  'garage',
  'dealer',
  'company',
  'parking',
  'hotel',
  'recruitment',
  'weigh',
  'ferry',
  'train',
  'city',
] as const

export type DestinationKind = (typeof KIND_LIST)[number]

export interface Destination {
  kind: DestinationKind
  /** 名稱（玩家語言或原名），有才填；城市填自身名稱。 */
  name?: string
  /** 城市在玩家語言的名稱，與原名不同時才有。 */
  localized?: string
  /** 所在城市（玩家語言）與其 id（存檔所用的寫法）。 */
  city?: string
  cityId?: string
  /** 經度、緯度 */
  at: [number, number]
  /** 遊戲導航前往的地圖節點（uid，十六進位）。 */
  node: string
  /** 服務區內車道另一端的節點：路線去到較後經過的那個。 */
  also?: string
}

const KINDS: ReadonlySet<string> = new Set(KIND_LIST)

// 每個地點檔案只載入一次，key 為檔案位址。
const loading = new Map<string, Promise<Destination[] | null>>()

/** 匯出資料逐筆驗形：種類要認得、選填文字要是字串、節點與座標要齊。 */
function isUsablePlace(place: Destination): boolean {
  const optionalText = (value: unknown) => value === undefined || typeof value === 'string'
  return Boolean(
    place &&
    KINDS.has(place.kind) &&
    optionalText(place.name) &&
    optionalText(place.localized) &&
    optionalText(place.city) &&
    typeof place.node === 'string' &&
    Array.isArray(place.at) &&
    place.at.length === 2 &&
    place.at.every((each) => Number.isFinite(each)),
  )
}

/** 抓取一個地點檔案；不是清單或抓不到都回 `null`。 */
async function fetchPlaces(url: string): Promise<Destination[] | null> {
  try {
    const response = await fetch(url, { signal: AbortSignal.timeout(15_000) })
    if (!response.ok) return null
    const data: unknown = await response.json()
    return Array.isArray(data) ? (data as Destination[]).filter(isUsablePlace) : null
  } catch {
    return null
  }
}

/** 一張地圖的地點（其 `places` 檔案），每個檔案只載入一次。 */
function loadPlaces(url: string): Promise<Destination[] | null> {
  const cached = loading.get(url)
  if (cached) return cached
  const pending = fetchPlaces(url)
  loading.set(url, pending)
  // 失敗不永久快取，下次需要或主機再告知地圖時重試。
  void pending.then((data) => {
    if (data === null && loading.get(url) === pending) loading.delete(url)
  })
  return pending
}

/** 目前地圖的地點：`null` 為沒有，`undefined` 為載入中（需要時才首次抓取）。 */
export function usePlaces(): Destination[] | null | undefined {
  const map = useMapData()
  const url = map?.places ?? null
  const [loaded, setLoaded] = useState<{
    url: string
    places: Destination[] | null
  } | null>(null)
  // 與地圖本身相同：載入失敗後主機再告知地圖便重試，不必等重新掛載。
  const [attempt, setAttempt] = useState(0)
  useEffect(
    () =>
      onMapChange(() => {
        if (loaded?.url === url && loaded.places === null) setAttempt((count) => count + 1)
      }),
    [loaded, url],
  )
  useEffect(() => {
    if (!url) return
    let current = true
    loadPlaces(url).then((places) => current && setLoaded({ url, places }))
    return () => {
      current = false
    }
  }, [url, attempt])
  if (map === undefined) return undefined
  if (!url) return null
  return loaded?.url === url ? loaded.places : undefined
}

/** 顯示用的地點名：城市用玩家語言的名稱，否則原名，再否則用類別通稱 `generic`。 */
export function nameOf(place: Destination, generic: string): string {
  return place.localized ?? place.name ?? generic
}

/**
 * 把文字摺疊成可比對的形式：轉小寫、去掉重音符號、土耳其文有點與
 * 無點的 i 視為相同、平假名轉片假名（日文鍵盤打平假名，遊戲地名
 * 用片假名：ぱり 要找得到パリ）。
 */
export function fold(text: string): string {
  const lowered = text.toLocaleLowerCase('tr').normalize('NFD')
  const unaccented = lowered.replace(/\p{M}/gu, '').replace(/ı/g, 'i')
  return unaccented.replace(/[ぁ-ゖ]/g, (kana) => String.fromCharCode(kana.charCodeAt(0) + 0x60))
}

/** 摺疊後按非文字數字切詞，丟掉空段。 */
const wordsOf = (text: string): string[] =>
  fold(text)
    .split(/[^\p{L}\p{N}]+/u)
    .filter(Boolean)

/** 地點離 `from`（經度、緯度）多遠，單位米；沒有 `from` 為 `Infinity`。 */
export function distanceTo(place: Destination, from: [number, number] | null): number {
  return from ? metresBetween(place.at, from) : Infinity
}

/** 結果上限。 */
const RESULTS = 40

/**
 * 搜尋比對的優先組別：名稱以整串查詢開頭的最前（城市先於其他），
 * 其次名稱含齊每個查詢詞的，其餘（靠所在城市或類別名稱配上的）最後。
 */
function rankOf(place: Destination, asked: string[], whole: string, ownWords: string[]): number {
  const names = [place.name, place.localized].filter((name): name is string => !!name).map(fold)
  if (names.some((name) => name.startsWith(whole))) return place.kind === 'city' ? 0 : 1
  return asked.every((word) => ownWords.some((there) => there.startsWith(word))) ? 2 : 3
}

/**
 * 符合 `query` 的地點：查詢的每個詞都要是地點名稱、所在城市或類別名稱
 * （`kindNames`，玩家語言：「fuel」找得到加油站）某個詞的開頭。
 * 排序先按組別（見 `rankOf`），組內離貨車（`from`）近的先。
 */
export function searchPlaces(
  places: readonly Destination[],
  query: string,
  from: [number, number] | null,
  kindNames: Record<DestinationKind, string>,
  distanceOf: (place: Destination) => number = (place) => distanceTo(place, from),
): Destination[] {
  const asked = wordsOf(query)
  if (asked.length === 0) return []
  const whole = fold(query.trim())

  const matches: { place: Destination; group: number; distance: number }[] = []
  for (const place of places) {
    const ownWords = wordsOf(`${place.name ?? ''} ${place.localized ?? ''}`)
    const searchable = [...ownWords, ...wordsOf(place.city ?? ''), ...wordsOf(kindNames[place.kind])]
    if (!asked.every((word) => searchable.some((there) => there.startsWith(word)))) continue
    matches.push({
      place,
      group: rankOf(place, asked, whole, ownWords),
      distance: distanceOf(place),
    })
  }

  matches.sort((a, b) => a.group - b.group || a.distance - b.distance)
  return matches.slice(0, RESULTS).map(({ place }) => place)
}

/** 離 `from` 最近的 `kind` 類地點，最多 `count` 個。 */
export function nearestOfKind(
  places: readonly Destination[],
  kind: DestinationKind,
  from: [number, number] | null,
  count = RESULTS,
): Destination[] {
  const ofKind = places.filter((place) => place.kind === kind)
  const measured = ofKind.map((place) => ({
    place,
    distance: distanceTo(place, from),
  }))
  measured.sort((a, b) => a.distance - b.distance)
  return measured.slice(0, count).map(({ place }) => place)
}

/** 玩家自己的車庫（存檔說已擁有的城市），總部所在城市排最前。 */
export function ownGarages(
  places: readonly Destination[],
  owned: readonly string[],
  headquarters: string | null,
): Destination[] {
  const mine = places.filter(
    (place) => place.kind === 'garage' && place.cityId !== undefined && owned.includes(place.cityId),
  )
  return mine.sort((a, b) => Number(b.cityId === headquarters) - Number(a.cityId === headquarters))
}
