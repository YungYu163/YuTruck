import { useCallback, useEffect, useState } from 'react'
import { COMPANION_FILES, type Customizations, fileUrl } from '../shared/customize'
import { call, IN_APP, on } from './bridge'

// 玩家自訂桌布與圖示集的 companion 側接線：列出、加入、移除，
// 全部經主機指令完成；檔案本身由主機保管與檢查。

/** 加入的結果：成功保留下來的名稱，以及被略過的檔案與原因。 */
export interface Added {
  added: string[]
  problems: { file: string; reason: AddProblem }[]
}

export type AddProblem = 'notAnImage' | 'tooLarge' | 'unknownName' | 'twice' | 'unreadable'

/** 玩家檔案的根地址：程式內用主機提供的，預覽環境用站台根目錄。 */
export const FILES_BASE = IN_APP ? COMPANION_FILES : '/'

/** 把玩家檔案的相對路徑換成 companion 可載入的地址。 */
export function customFile(path: string): string {
  return fileUrl(FILES_BASE, path)
}

/**
 * 目前的桌布與圖示集清單。開啟時列一次；refresh 供增刪之後重列。
 * 列不到時保留舊清單（初次為 null），錯誤只寫主控台不打擾玩家。
 */
export function useCustomizations(): { custom: Customizations | null; refresh(): void } {
  const [custom, setCustom] = useState<Customizations | null>(null)
  const refresh = useCallback(() => {
    call<Customizations>('customize_list').then(setCustom, (error: unknown) =>
      console.error('The wallpapers and icon sets could not be listed', error),
    )
  }, [])
  useEffect(refresh, [refresh])
  return { custom, refresh }
}

/**
 * 選檔視窗關閉、開始複製檢查時通知 handler（大圖或 zip 可能要等一會，
 * 介面藉此顯示忙碌狀態）。回傳取消訂閱函數。
 */
export function onAdding(handler: () => void): () => void {
  return on('customize-adding', handler)
}

/**
 * 加入桌布：開 Windows 選檔視窗（標題 title、篩選 kinds），
 * folder 為真時改選整個資料夾；淺深色配對檔（如 silk.jpg 與
 * silk.dark.jpg）一併處理。取消回傳 null。
 */
export function addWallpapers(folder: boolean, title: string, kinds: string): Promise<Added | null> {
  return call('add_wallpapers', { folder, title, kinds })
}

/** 加入圖示集：選資料夾，或 zip 為真時選 .zip；取消回傳 null。 */
export function addIconSet(zip: boolean, title: string, kinds: string): Promise<Added | null> {
  return call('add_icon_set', { zip, title, kinds })
}

export function removeWallpaper(id: string): Promise<void> {
  return call('remove_wallpaper', { id })
}

export function removeIconSet(name: string): Promise<void> {
  return call('remove_icon_set', { name })
}
