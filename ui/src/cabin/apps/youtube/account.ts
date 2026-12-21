// 帳戶頭像只接受 Google 圖片網域，與主機端放行的來源一致；其他來源一律視為無頭像。
const AVATAR_ORIGINS: readonly string[] = [
  'https://yt3.ggpht.com/',
  'https://yt3.googleusercontent.com/',
  'https://lh3.googleusercontent.com/',
]

/** 駕駛室顯示用的 YouTube 帳戶狀態（YouTube Music 共用同一形狀）。 */
export interface Account {
  signedIn: boolean
  avatar: string | null
}

function usableAvatar(value: unknown): string | null {
  if (typeof value !== 'string') return null
  return AVATAR_ORIGINS.some((origin) => value.startsWith(origin)) ? value : null
}

/**
 * 驗證本機保存的帳戶資料：啟動時先顯示保存值，主機回報後再取代。
 * 形狀不合或未登入時不保留頭像；完全無法辨認則回傳 null。
 */
export function keptAccount(kept: unknown): Account | null {
  if (typeof kept !== 'object' || kept === null) return null
  const record = kept as Record<string, unknown>
  if (typeof record.signedIn !== 'boolean') return null
  return {
    signedIn: record.signedIn,
    avatar: record.signedIn ? usableAvatar(record.avatar) : null,
  }
}
