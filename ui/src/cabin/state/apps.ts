import type { AppIconRole } from '../../shared/icons'

/** Every app YestPlay knows, in Home grid order. Phone, Messages, Calendar, Weather, Player and Safari were
 * removed (owner 2026-12-21): the cab keeps what driving uses. */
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

/** An app: its id and icon (its name is in the cabin's language: state/text.ts). */
export interface AppDefinition {
  id: AppId
  icon: AppIconRole
}

export const APPS: Record<AppId, AppDefinition> = {
  maps: { id: 'maps', icon: 'maps' },
  music: { id: 'music', icon: 'music' },
  spotify: { id: 'spotify', icon: 'spotify' },
  youtube: { id: 'youtube', icon: 'youtube' },
  youtubeMusic: { id: 'youtubeMusic', icon: 'youtubeMusic' },
  podcasts: { id: 'podcasts', icon: 'podcasts' },
  reefer: { id: 'reefer', icon: 'reefer' },
  settings: { id: 'settings', icon: 'settings' },
}

export function isAppId(value: unknown): value is AppId {
  return typeof value === 'string' && (APP_IDS as readonly string[]).includes(value)
}

/** Not in this release: Podcasts. Its id stays (its icon, players' icon sets), but it's not on Home, and a saved
 * screen or recent can't open it. */
const NEXT_RELEASE: ReadonlySet<AppId> = new Set<AppId>(['podcasts'])

export const RELEASED_APP_IDS: readonly AppId[] = APP_IDS.filter((id) => !NEXT_RELEASE.has(id))

export function isReleasedApp(value: unknown): value is AppId {
  return isAppId(value) && !NEXT_RELEASE.has(value)
}
