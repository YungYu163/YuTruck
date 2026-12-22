import { useEffect, useState } from 'react'
import { checkGame, type GameCheck, type SetupState } from '../setup'
import type { SignedIn } from '../accounts'
import type { Customizations } from '../../shared/customize'
import type { MapProgress } from '../mapProgress'
import type { HostStatus } from '../useHostStatus'
import type { SettingsState } from '../useSettings'
import type { CompanionWords, ResolvedCompanionWords } from './words'

/** 同伴程式每一頁所接收的資料。 */
export interface PageProps {
  status: HostStatus | null
  settings: SettingsState
  setup: SetupState
  /** 重新讀取設定狀態（在設定頁把程式裝入某款遊戲之後）。 */
  refreshSetup(): void
  cw: ResolvedCompanionWords
  /** 每款已設定遊戲的檢查結果（設定頁與地圖頁顯示），以資料夾為鍵，檢查後才有。 */
  checks: Record<string, GameCheck>
  /** 正在準備的地圖進度，地圖頁進度條與左欄所顯示者（mapProgress.ts）。 */
  mapProgress: MapProgress
  checked(dir: string, check: GameCheck): void
  /** 各服務是否已登入（上次得知的狀態；`null` 表示正在查詢）。 */
  signedIn: SignedIn
  /** 開啟解除安裝面板。 */
  uninstall(): void
  /** 開啟語言面板。 */
  chooseLanguage(): void
  /** 玩家自備的桌布與圖示集（列出前為 `null`），以及變更後重新列出的方法。 */
  custom: Customizations | null
  refreshCustom(): void
  /** 由頭重看教學。 */
  tutorial(): void
}

/** YestPlay 目前的狀態（來自引擎回報）：左欄名稱下的一行，以及螢幕頁的標題。 */
export type ScreenState = 'starting' | 'stopped' | 'noGame' | 'unsupported' | 'notInCab' | 'live' | 'original'

export function screenState(status: HostStatus | null): ScreenState {
  if (!status) return 'starting'
  if (status.error) return 'stopped'
  if (!status.gameConnected) return 'noGame'
  // 玩家身處的貨車不支援顯示 YestPlay（外掛程式的判定：螢幕是遊戲原生的，
  // 或根本沒有 YestPlay 螢幕），不論是否身在駕駛室。
  if (status.truckSupported === false) return 'unsupported'
  if (!status.screenDrawing) return 'notInCab'
  return status.yestplayOpen === false ? 'original' : 'live'
}

/** 地圖等待記憶體釋放時的說明：需要多少、尚有多少，以 GB 計並按玩家語言的寫法顯示。 */
export function memoryNote(cw: CompanionWords, locale: string, needed: number, free: number): string {
  const gb = (bytes: number) => new Intl.NumberFormat(locale, { maximumFractionDigits: 1 }).format(bytes / 1e9)
  return cw.map.memory.note.text.replace('{needed}', gb(needed)).replace('{free}', gb(free))
}

/** 第一次開啟顯示遊戲的頁面時，逐款檢查已設定的遊戲（結果保留給其他頁面共用）；
 * 無法檢查時回傳錯誤訊息。 */
export function useGameCheck({ setup, checks, checked, cw }: PageProps): string | null {
  const [error, setError] = useState<string | null>(null)
  const unchecked = setup.games.map((game) => game.dir).filter((dir) => !checks[dir])
  const key = unchecked.join('|')
  useEffect(() => {
    if (!unchecked.length) return
    let active = true
    for (const dir of unchecked) {
      checkGame(dir)
        .then((result) => active && checked(dir, result))
        .catch((e: unknown) => active && setError(String(e)))
    }
    return () => {
      active = false
    }
    // 尚未檢查的遊戲集合一有變化便重新檢查。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, checked])
  // 未設定任何遊戲：無可檢查（不要一直等下去）。
  return setup.games.length ? error : cw.values.noGame
}

/** 已設定的遊戲是否全部檢查過。 */
export function allChecked({ setup, checks }: Pick<PageProps, 'setup' | 'checks'>): boolean {
  return setup.games.every((game) => checks[game.dir])
}
