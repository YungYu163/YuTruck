import { create } from 'zustand'

/**
 * 設定頁的導航狀態。
 *
 * 頁面分三層：清單頁、清單每列開啟的頁（外觀、牆紙、儀表板、正在播放、
 * 聲音、日期與時間），以及頁中再開的頁（外觀內的文字大小、聲音內的等化器）。
 */
export type SettingsPage =
  'list' | 'appearance' | 'textSize' | 'wallpaper' | 'dashboard' | 'nowPlaying' | 'sound' | 'equalizer' | 'dateTime'

/** 頁中頁的上一層：返回時回到所屬的頁，而非直接回清單。未列出的頁上一層一律是清單。 */
export const PARENT: Partial<Record<SettingsPage, SettingsPage>> = {
  textSize: 'appearance',
  equalizer: 'sound',
}

interface SettingsState {
  /** 目前顯示的頁；關閉設定後保留，下次開啟回到原處。 */
  page: SettingsPage
  /**
   * 上一次換頁的方向，決定新頁的滑入動畫：
   * `in` 由右滑入、`back` 由左滑回、`none` 不滑（剛開啟時跟隨視窗出現）。
   */
  went: 'none' | 'in' | 'back'
  /** 開啟指定頁，方向記為向內。 */
  open(page: SettingsPage): void
  /** 返回上一層（見 PARENT），方向記為向外；已在清單時留在清單。 */
  back(): void
}

export const useSettings = create<SettingsState>()((set) => ({
  page: 'list',
  went: 'none',
  open: (page) => set({ page, went: 'in' }),
  back: () =>
    set((state) => ({
      page: PARENT[state.page] ?? 'list',
      went: 'back',
    })),
}))
