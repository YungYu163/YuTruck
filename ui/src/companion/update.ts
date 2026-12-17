import { call, on } from './bridge'

/** An upstream update offer shape, retained for compatibility. YestPlay never installs upstream builds. */
export interface Offer {
  version: string
  /** What's new: the changelog's notes for it (Markdown, a list). */
  notes: string
  /** When it was released, `YYYY-MM-DD`. */
  date: string | null
}

/** How far the download is. */
export interface Progress {
  done: number
  total: number | null
}

/**
 * YestPlay is a fork, so the upstream WestPlay updater is deliberately disabled: accepting an official build
 * would replace this edition and its native reefer app. Fork updates are installed from YestPlay releases.
 */
export function useUpdateOffer(): Offer | null {
  return null
}

/** Looks for a fork update. None is configured in this edition. */
export function lookForUpdate(): Promise<Offer | null> {
  return Promise.resolve(null)
}

/** Installs the update found: comes back only if it couldn't (WestPlay quits for the installer). */
export function installUpdate(): Promise<void> {
  return call('install_update')
}

/** Follows the download of the update being installed. */
export function onUpdateProgress(handler: (progress: Progress) => void): () => void {
  return on<Progress>('update-progress', handler)
}

/** The notes' lines: the changelog's list items, without their Markdown, each whole (the changelog wraps an
 * item onto indented lines after its first). */
export function noteLines(notes: string): string[] {
  const items: string[] = []
  let inItem = false
  for (const raw of notes.split('\n')) {
    const line = raw.trim()
    if (line.startsWith('- ') || line.startsWith('* ')) {
      items.push(line.slice(2))
      inItem = true
    } else if (inItem && line && /^\s/.test(raw)) {
      items[items.length - 1] += ` ${line}`
    } else {
      inItem = false
    }
  }
  return items.map((item) => item.replace(/\*\*(.+?)\*\*/g, '$1').replace(/`(.+?)`/g, '$1'))
}
