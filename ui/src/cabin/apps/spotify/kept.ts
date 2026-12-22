import type { SpotifyItem } from '../../../shared/host'

/**
 * 帳戶快取：Spotify 回應偏慢，故把首頁「最近播放」一帶（頂部捷徑格與最近播放架）
 * 和「你的音樂庫」清單存起，開 app 即先顯示，待新答案到達再換上。
 * 登出時整份清走；除此以外不保存任何帳戶資料。
 */
export interface Kept {
  /** 首頁頂部的捷徑格。 */
  shortcuts: SpotifyItem[]
  /** 首頁最近播放架（標題連卡片）。 */
  recent: { title: string; items: SpotifyItem[] } | null
  /** 「你的音樂庫」清單；未存過為 null。 */
  library: SpotifyItem[] | null
}

// 持久化鍵名沿用舊值，令已存的快取繼續有效。
const STORAGE_KEY = 'yestplay.spotify.kept'
const EMPTY: Kept = { shortcuts: [], recent: null, library: null }

// 各欄位上限：讀回時逐項截斷，免得損壞或被竄改的儲存拖垮介面。
const LIMITS = { uri: 200, name: 300, by: 300, description: 500, title: 200 }
const COUNTS = { shortcuts: 8, recent: 20, library: 500 }

const ALLOWED_KINDS: ReadonlySet<string> = new Set(['playlist', 'album', 'artist', 'show', 'liked', 'track'])
/** 封面只接受 Spotify 自家圖床（i.scdn.co、mosaic.scdn.co、image-cdn-*.spotifycdn.com 等）。 */
const COVER_HOST = /^https:\/\/([a-z0-9-]+\.)*(scdn\.co|spotifycdn\.com)\//
const HEX_COLOR = /^#[0-9a-f]{6}$/i
const FALLBACK_COLOR = '#333333'

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null
}

function clipped(value: unknown, most: number): string {
  return typeof value === 'string' ? value.slice(0, most) : ''
}

/** 驗證單一項目：只留項目本身的欄位，封面須出自 Spotify 圖床；不合格整項丟棄。 */
function sanitizeItem(raw: unknown): SpotifyItem | null {
  if (!isRecord(raw)) return null
  const { uri, kind, name } = raw
  if (typeof uri !== 'string' || !uri.startsWith('spotify:') || uri.length > LIMITS.uri) return null
  if (typeof name !== 'string' || typeof kind !== 'string' || !ALLOWED_KINDS.has(kind)) return null
  const item: SpotifyItem = {
    uri,
    kind: kind as SpotifyItem['kind'],
    name: name.slice(0, LIMITS.name),
    by: clipped(raw.by, LIMITS.by),
    description: clipped(raw.description, LIMITS.description),
    image: typeof raw.image === 'string' && COVER_HOST.test(raw.image) ? raw.image : null,
    color: typeof raw.color === 'string' && HEX_COLOR.test(raw.color) ? raw.color : FALLBACK_COLOR,
  }
  if (typeof raw.songs === 'number') item.songs = raw.songs
  if (raw.pinned === true) item.pinned = true
  if (raw.downloaded === true) item.downloaded = true
  return item
}

function sanitizeList(raw: unknown, most: number): SpotifyItem[] {
  if (!Array.isArray(raw)) return []
  const clean: SpotifyItem[] = []
  for (const entry of raw) {
    const item = sanitizeItem(entry)
    if (item) clean.push(item)
    if (clean.length >= most) break
  }
  return clean
}

function loadRaw(): string | null {
  try {
    return localStorage.getItem(STORAGE_KEY)
  } catch {
    return null
  }
}

/** 讀回快取，只保留驗證通過的內容；無儲存或內容損壞時回傳空快取。 */
export function readKept(stored: string | null = loadRaw()): Kept {
  if (!stored) return EMPTY
  let parsed: unknown
  try {
    parsed = JSON.parse(stored)
  } catch {
    return EMPTY
  }
  if (!isRecord(parsed)) return EMPTY
  const shelf = isRecord(parsed.recent) ? parsed.recent : null
  return {
    shortcuts: sanitizeList(parsed.shortcuts, COUNTS.shortcuts),
    recent:
      shelf && typeof shelf.title === 'string'
        ? { title: shelf.title.slice(0, LIMITS.title), items: sanitizeList(shelf.items, COUNTS.recent) }
        : null,
    library: Array.isArray(parsed.library) ? sanitizeList(parsed.library, COUNTS.library) : null,
  }
}

/** 更新快取其中一部分（首頁或音樂庫），其餘維持原樣。 */
export function keep(part: Partial<Kept>): void {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify({ ...readKept(), ...part }))
  } catch {
    // 存不到便算，下次照常向 Spotify 查詢。
  }
}

/** 登出時忘記全部快取。 */
export function forgetKept(): void {
  try {
    localStorage.removeItem(STORAGE_KEY)
  } catch {
    // 本來沒有，或無從移除。
  }
}
