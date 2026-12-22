import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'

/**
 * companion 與主程式之間的通道。
 * 在正式程式內走 Tauri 的指令與事件；在一般瀏覽器開啟時改走
 * preview.ts 提供的範例回應，令各頁面無需主程式與遊戲也能檢視。
 */

/** 目前是否身處正式程式的視窗內（以 Tauri 注入的全域標記判斷）。 */
export const IN_APP = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window

// ── 預覽模組（只在瀏覽器預覽時才載入，且只載入一次） ──────────────

type PreviewModule = typeof import('./preview')

let previewPromise: Promise<PreviewModule> | null = null

function previewModule(): Promise<PreviewModule> {
  previewPromise ??= import('./preview')
  return previewPromise
}

// ── 指令 ──────────────────────────────────────────────────────────

/** 執行主程式的一個指令；預覽時由範例資料作答。 */
export function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  if (IN_APP) return invoke<T>(command, args)
  return previewModule().then((preview) => preview.answer(command, args) as Promise<T>)
}

/** companion 視窗是否在最前方：正式程式問 Windows，預覽時問瀏覽器焦點。 */
export function windowInFront(): Promise<boolean> {
  return IN_APP ? invoke<boolean>('window_in_front') : Promise.resolve(document.hasFocus())
}

// ── 事件訂閱 ──────────────────────────────────────────────────────

const RETRY_BASE_MS = 1000
const RETRY_CAP_MS = 30_000

/** 訂閱失敗後的退避間隔：逐次加倍，封頂三十秒。 */
function retryDelayMs(attempt: number): number {
  return Math.min(RETRY_CAP_MS, RETRY_BASE_MS * 2 ** attempt)
}

/** 開啟一次訂閱，回傳取消訂閱的方法；正式與預覽兩條路徑在此分流。 */
function openSubscription<T>(event: string, handler: (payload: T) => void): Promise<() => void> {
  if (IN_APP) return listen<T>(event, (message) => handler(message.payload))
  return previewModule().then((preview) => preview.subscribe(event, handler as (payload: unknown) => void))
}

/**
 * 訂閱主程式的一個事件，回傳停止訂閱的方法。
 * 訂閱失敗不會靜默凍結狀態或設定：只要訂閱仍然需要，
 * 便以退避間隔重試；首次失敗會記錄到主控台。
 */
export function on<T>(event: string, handler: (payload: T) => void): () => void {
  let cancelled = false
  let unlisten: (() => void) | null = null
  let retryTimer: ReturnType<typeof setTimeout> | null = null

  const attemptSubscribe = (attempt: number): void => {
    if (cancelled) return
    openSubscription(event, handler).then(
      (stop) => {
        // 訂閱完成前已被取消：立即解除，不留下無人管理的監聽。
        if (cancelled) stop()
        else unlisten = stop
      },
      (error: unknown) => {
        if (attempt === 0) console.error(`Listening for ${event} failed`, error)
        if (!cancelled) {
          retryTimer = setTimeout(() => attemptSubscribe(attempt + 1), retryDelayMs(attempt))
        }
      },
    )
  }

  attemptSubscribe(0)

  return () => {
    cancelled = true
    if (retryTimer !== null) clearTimeout(retryTimer)
    unlisten?.()
  }
}

// ── 版本與預覽參數 ────────────────────────────────────────────────

/** 程式版本：正式程式讀自身版本，預覽時讀建置注入的工作區版本。 */
export function appVersion(): Promise<string> {
  if (IN_APP) return import('@tauri-apps/api/app').then((app) => app.getVersion())
  return Promise.resolve(__YESTPLAY_VERSION__)
}

/** 只在預覽時有效：網址帶 `?tutorial`（或 `?tutorial=launch`）時開啟教學。 */
function previewTutorial(): 'lesson' | 'launch' | null {
  if (IN_APP) return null
  const value = new URLSearchParams(location.search).get('tutorial')
  if (value === null) return null
  return value === 'launch' ? 'launch' : 'lesson'
}

export const PREVIEW_TUTORIAL: 'lesson' | 'launch' | null = previewTutorial()
