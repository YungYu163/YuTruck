/**
 * 按角色取應用圖示：介面只會指定角色與外觀（淺色／深色），
 * 因此更換整套圖示只需改這一個檔。
 *
 * 內置圖示是 YestPlay 自家原創設計，放在 public/icons/yestplay，
 * 每個角色各有淺、深兩款：淺色款為淺冰藍卡配 petrol 圖形，
 * 深色款為深青卡配冰藍圖形。
 */
export type AppIconRole =
  | 'maps'
  | 'music'
  | 'spotify'
  | 'podcasts'
  | 'settings'
  | 'reefer'
  | 'youtube'
  | 'youtubeMusic'

/** 每個角色對應的檔案名稱（不含外觀後綴與副檔名）。 */
const FILE_NAMES: ReadonlyArray<readonly [AppIconRole, string]> = [
  ['maps', 'maps'],
  ['music', 'music'],
  ['spotify', 'spotify'],
  ['podcasts', 'podcasts'],
  ['settings', 'settings'],
  ['reefer', 'reefer'],
  ['youtube', 'youtube'],
  ['youtubeMusic', 'youtube-music'],
]

const FILES = Object.fromEntries(FILE_NAMES) as Record<AppIconRole, string>

/** 內置圖示的路徑：`role` 在淺色或深色畫面所用的那一款。 */
export function appIcon(role: AppIconRole, look: 'light' | 'dark' = 'light'): string {
  return `/icons/yestplay/${FILES[role]}.${look}.svg`
}
