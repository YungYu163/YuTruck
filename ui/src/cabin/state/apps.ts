import type { AppIconRole } from '../../shared/icons'

// 駕駛室應用清單：次序即主畫面格子的次序。電話、訊息、日曆、天氣、
// 播放器與 Safari 已於 2026-12-21 移除，車機只留行車真正用得上的。
export const APP_IDS = [
  'maps',
  'music',
  'spotify',
  'youtube',
  'youtubeMusic',
  'podcasts',
  'reefer',
  'settings',
] as const

export type AppId = (typeof APP_IDS)[number]

/** 一個應用的登記資料；顯示名稱不在這裏，隨駕駛室語言走（state/text.ts）。 */
export interface AppDefinition {
  id: AppId
  icon: AppIconRole
}

function define(id: AppId): AppDefinition {
  return { id, icon: id }
}

export const APPS: Record<AppId, AppDefinition> = {
  maps: define('maps'),
  music: define('music'),
  spotify: define('spotify'),
  youtube: define('youtube'),
  youtubeMusic: define('youtubeMusic'),
  podcasts: define('podcasts'),
  reefer: define('reefer'),
  settings: define('settings'),
}

export function isAppId(value: unknown): value is AppId {
  return typeof value === 'string' && (APP_IDS as readonly string[]).includes(value)
}

/**
 * 尚未推出的應用：Podcasts。id 保留（圖標與玩家的圖標包仍認得它），
 * 但不上主畫面，舊存檔的畫面或最近使用也不能把它打開。
 */
const NEXT_RELEASE: ReadonlySet<AppId> = new Set<AppId>(['podcasts'])

export const RELEASED_APP_IDS: readonly AppId[] = APP_IDS.filter((id) => !NEXT_RELEASE.has(id))

export function isReleasedApp(value: unknown): value is AppId {
  return isAppId(value) && !NEXT_RELEASE.has(value)
}
