/** 已要求播放的影片，最多等待主機播放器回報多久（毫秒）。 */
export const LOAD_MS = 20_000

/** 一次尚未被主機確認的播放要求：影片編號與提出時間。 */
export interface Loading {
  video: string
  at: number
}

type FollowResult = { shown: 'keep' | 'restore' | 'clear'; loading: Loading | null }

const KEEP: FollowResult = { shown: 'keep', loading: null }

/**
 * 以主機回報為準，決定畫面應顯示哪支影片。
 * 主機程序比頁面長壽：頁面重載後要還原正在播的影片；剛點播的影片則在
 * 等待期內先保留畫面，避免被上一支的舊回報蓋掉；主機未運行且無等待中
 * 的點播時，清除顯示。
 */
export function follow(
  shown: string | null,
  reported: string | null,
  loading: Loading | null,
  now: number,
): { shown: 'keep' | 'restore' | 'clear'; loading: Loading | null } {
  const stillWaiting = loading !== null && now - loading.at < LOAD_MS

  if (reported === null) {
    if (stillWaiting) return { shown: 'keep', loading }
    return shown === null ? KEEP : { shown: 'clear', loading: null }
  }
  // 主機已播到點播的那支：等待結束。
  if (loading?.video === reported) return KEEP
  // 點播仍在途中：主機回報的還是舊影片，先不跟隨。
  if (stillWaiting) return { shown: 'keep', loading }
  return reported === shown ? KEEP : { shown: 'restore', loading: null }
}
