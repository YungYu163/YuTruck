import type { AppId } from '../state/apps'
import type { Language } from '../state/text'

// 啟動快照：重型應用首次開啟（本頁載入後第一次）冷建置較慢，先顯示上次存下的
// 首幀靜態標記撐過視窗展開動畫，動畫完真身才掛載並取而代之；因快照即真身
// 首幀原樣，交接無視覺跳變。其後再開啟已是熱啟動，直接掛真身，不經快照。
// 快照按語言與淺／深外觀分開存，登入狀態亦隨首幀一併保存，不會閃出未登入畫面。

// 走快照開啟的應用：建置曾拖慢視窗動畫者。
export const COPIED: readonly AppId[] = ['music', 'spotify', 'youtubeMusic']

export function isCopied(app: AppId): boolean {
  return COPIED.includes(app)
}

// 版式版本：快照製作或呈現方式改變時遞增，舊版自然失效並於載入時清除。
const VERSION = 3
const KEY_PREFIX = 'yestplay.launchCopy.'
const CURRENT_PREFIX = `${KEY_PREFIX}v${VERSION}.`

// 載入時清走舊版快照，免得白佔儲存空間；儲存被封鎖則無事可清，吞掉例外。
try {
  for (const key of Object.keys(localStorage)) {
    if (key.startsWith(KEY_PREFIX) && !key.startsWith(CURRENT_PREFIX)) {
      localStorage.removeItem(key)
    }
  }
} catch {
  // 儲存不可用：照常開啟，只是沒有快照。
}

// 目前外觀：外殼帶淺色標記為 light，否則 dark。
function appearanceSuffix(): 'light' | 'dark' {
  return document.querySelector('.shell')?.classList.contains('appearance-light') ? 'light' : 'dark'
}

// 快照鍵名格式固定，改名會令既有快照失效，勿動。
export function copyKey(app: AppId, language: Language): string {
  return `${CURRENT_PREFIX}${app}.${language}.${appearanceSuffix()}`
}

// 讀取已存快照（視窗標記）；無存檔或儲存被封鎖回傳 null，改為直接開啟。
export function savedCopy(app: AppId, language: Language): string | null {
  try {
    return localStorage.getItem(copyKey(app, language))
  } catch {
    return null
  }
}

// 本頁載入後已開啟過的應用：再開啟屬熱啟動，不經快照。
const openedApps = new Set<AppId>()

export function openedBefore(app: AppId): boolean {
  return openedApps.has(app)
}

export function noteOpened(app: AppId): void {
  openedApps.add(app)
}

// 存下首幀標記作下次快照；儲存滿或被封鎖時吞掉例外，不影響本次開啟。
export function saveCopy(app: AppId, language: Language, markup: string): void {
  try {
    localStorage.setItem(copyKey(app, language), markup)
  } catch {
    // 存不下就算，下次首次開啟直接建置。
  }
}
