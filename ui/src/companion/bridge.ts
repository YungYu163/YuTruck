import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'

/**
 * The companion's line to the app (Tauri's commands and events). In the app it's Tauri's; opened in a plain
 * browser, to develop its pages, it's the preview's (preview.ts): sample answers and a status that ticks, so
 * every page can be seen without the app or the game.
 */
export const IN_APP = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window

type Preview = typeof import('./preview')
let preview: Promise<Preview> | null = null
const loadPreview = () => (preview ??= import('./preview'))

/** Runs one of the app's commands. */
export function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  if (IN_APP) return invoke<T>(command, args)
  return loadPreview().then((p) => p.answer(command, args) as Promise<T>)
}

/** Whether the companion's window is the one in front: Windows' word in the app, the browser's in the preview. */
export function windowInFront(): Promise<boolean> {
  return IN_APP ? invoke<boolean>('window_in_front') : Promise.resolve(document.hasFocus())
}

/** Listens to one of the app's events; returns how to stop. */
export function on<T>(event: string, handler: (payload: T) => void): () => void {
  let stopped = false
  let stop: (() => void) | null = null
  let retry: ReturnType<typeof setTimeout> | null = null
  const subscribe = (attempt: number) => {
    if (stopped) return
    const listening = IN_APP
      ? listen<T>(event, (message) => handler(message.payload))
      : loadPreview().then((p) => p.subscribe(event, handler as (payload: unknown) => void))
    listening.then(
      (unlisten) => {
        if (stopped) unlisten()
        else stop = unlisten
      },
      (error: unknown) => {
        // A failed subscription must not silently freeze status/settings for the whole run:
        // retry with backoff, capped, for as long as the listener is wanted.
        if (attempt === 0) console.error(`Listening for ${event} failed`, error)
        if (!stopped) retry = setTimeout(() => subscribe(attempt + 1), Math.min(30_000, 1000 * 2 ** attempt))
      },
    )
  }
  subscribe(0)
  return () => {
    stopped = true
    if (retry !== null) clearTimeout(retry)
    stop?.()
  }
}

/** WestPlay's version: the app's own; in the preview, the workspace's (vite.config.ts). */
export function appVersion(): Promise<string> {
  if (IN_APP) return import('@tauri-apps/api/app').then((app) => app.getVersion())
  return Promise.resolve(__WESTPLAY_VERSION__)
}

/** In the preview only: `?tutorial` (or `?tutorial=launch`) opens the tutorial, as the onboarding's end does. */
export const PREVIEW_TUTORIAL: 'lesson' | 'launch' | null = IN_APP
  ? null
  : (() => {
      const value = new URLSearchParams(location.search).get('tutorial')
      return value === null ? null : value === 'launch' ? 'launch' : 'lesson'
    })()
