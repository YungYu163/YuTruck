/** The overlapping music/video apps the player can show or hide on Home (companion Customize).
 * Default: all shown. Maps, Reefer and Settings always show. */
export const TOGGLEABLE_APPS = ['music', 'spotify', 'youtube', 'youtubeMusic'] as const
export type ToggleableApp = (typeof TOGGLEABLE_APPS)[number]
export type AppShow = Record<ToggleableApp, boolean>
export const ALL_APPS_SHOWN: AppShow = { music: true, spotify: true, youtube: true, youtubeMusic: true }

/** A show choice as the host may send it: missing or invalid means shown. */
export function toAppShow(value: unknown): AppShow {
  const told = (value ?? {}) as Partial<Record<ToggleableApp, unknown>>
  return {
    music: told.music !== false,
    spotify: told.spotify !== false,
    youtube: told.youtube !== false,
    youtubeMusic: told.youtubeMusic !== false,
  }
}

/** The toggleable apps in Customize list order: the shown ones first, the hidden ones below, each group keeping
 * its usual order. The list follows the switches at once: turning one off sends it below the shown ones, turning
 * it back on brings it back up among them. */
export function sortedToggleableApps(shown: Partial<AppShow> | undefined): ToggleableApp[] {
  return [...TOGGLEABLE_APPS].sort((a, b) => Number(shown?.[b] !== false) - Number(shown?.[a] !== false))
}
