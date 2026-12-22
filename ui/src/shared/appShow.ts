/**
 * 主畫面可顯示／隱藏的應用：功能重疊的音樂與影片類應用，玩家可在同伴程式的
 * 自訂頁逐個開關；地圖、冷藏與設定恆常顯示，不在此列。預設全部顯示。
 */
export const TOGGLEABLE_APPS = ['music', 'spotify', 'youtube', 'youtubeMusic'] as const

export type ToggleableApp = (typeof TOGGLEABLE_APPS)[number]

/** 每個可開關應用目前是否顯示。 */
export type AppShow = Record<ToggleableApp, boolean>

export const ALL_APPS_SHOWN: AppShow = {
  music: true,
  spotify: true,
  youtube: true,
  youtubeMusic: true,
}

/**
 * 把主機傳來的原始值整理成完整的顯示設定：只有明確的 false 才算隱藏，
 * 缺漏或不合規格的值一律視為顯示。
 */
export function toAppShow(value: unknown): AppShow {
  const told = (value ?? {}) as Partial<Record<ToggleableApp, unknown>>
  const shown = {} as AppShow
  for (const app of TOGGLEABLE_APPS) {
    shown[app] = told[app] !== false
  }
  return shown
}

/**
 * 自訂清單的排列：顯示中的排在前面、隱藏的排在後面，兩組各自保持慣常次序。
 * 清單即時跟隨開關——關掉一個便沉到顯示組之下，重新開啟便回到組內原位。
 */
export function sortedToggleableApps(shown: Partial<AppShow> | undefined): ToggleableApp[] {
  const visible: ToggleableApp[] = []
  const hidden: ToggleableApp[] = []
  for (const app of TOGGLEABLE_APPS) {
    ;(shown?.[app] === false ? hidden : visible).push(app)
  }
  return [...visible, ...hidden]
}
