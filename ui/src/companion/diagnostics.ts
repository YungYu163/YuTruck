import type { GameInfo, GameKind } from './setup'

const GAME_NAMES: Record<GameKind, string> = {
  ets2: 'Euro Truck Simulator 2',
  ats: 'American Truck Simulator',
}
import type { HostStatus, MapStatus } from './useHostStatus'
import type { Settings } from './useSettings'

/** One recent companion failure, kept only in memory for the diagnostics report. */
export interface DiagnosticError {
  at: string
  message: string
}

const MAX_ERRORS = 8
const recentErrors: DiagnosticError[] = []
let captureInstalled = false

/** Removes the player's Windows account name and home folder from text meant to be shared for support. */
export function redactPrivatePaths(text: string): string {
  return text
    // A home folder on a drive, however written (also drive-relative `C:Users\...`).
    .replace(/(?:\\\\\?\\)?[A-Za-z]:[\\/]?Users[\\/][^\\/\r\n]+/gi, '%USERPROFILE%')
    // A home folder on a share: `\\server\share\Users\...`, `\\server\Users\...` (the share is
    // Users itself), the `\\?\UNC\` long-path form, and forward-slash UNC. The server and share
    // names go too; they can name the player's own machine.
    .replace(
      /(?:\\\\\?\\UNC\\|\\\\|\/\/)[^\\/\s]+(?:[\\/][^\\/\s]+)?[\\/]Users[\\/][^\\/\r\n]+/gi,
      '%USERPROFILE%',
    )
    // Any other path through a Users folder (`\Users\...`, `Users\...`, `D:\Games\Users\...`):
    // the name after Users is an account name wherever the folder sits.
    .replace(/(^|[\\/\s"'(=])Users([\\/])[^\\/\r\n]+/gi, '$1Users$2<redacted>')
    .replace(/\/(?:home|Users)\/[^/\r\n]+/g, '~')
}

/** Records a failure for the report (bounded, redacted, never sent anywhere by itself). */
export function recordDiagnosticError(error: unknown, at = new Date()): void {
  const message = error instanceof Error ? `${error.name}: ${error.message}` : String(error)
  const clean = redactPrivatePaths(message).slice(0, 500)
  // A page retry plus the window handler can report the same failure twice; keep the root cause.
  if (recentErrors.at(-1)?.message === clean) return
  recentErrors.push({ at: at.toISOString(), message: clean })
  if (recentErrors.length > MAX_ERRORS) recentErrors.splice(0, recentErrors.length - MAX_ERRORS)
}

export function diagnosticErrors(): readonly DiagnosticError[] {
  return recentErrors
}

/** Captures unhandled companion errors once, so About can include them instead of losing them. */
export function installDiagnosticCapture(): void {
  if (captureInstalled || typeof window === 'undefined') return
  captureInstalled = true
  window.addEventListener('error', (event) => recordDiagnosticError(event.error ?? event.message))
  window.addEventListener('unhandledrejection', (event) => recordDiagnosticError(event.reason))
}

function mapLine(map: MapStatus): string {
  switch (map.state) {
    case 'building':
      return `building ${Math.round(map.done * 100)}% (${map.stage})`
    case 'waitingForMemory':
      return `waiting for memory (${(map.free / 1e9).toFixed(1)} of ${(map.needed / 1e9).toFixed(1)} GB free)`
    case 'failed':
      return `failed: ${redactPrivatePaths(map.error)}`
    default:
      return map.state
  }
}

export interface DiagnosticInput {
  version: string
  state: string
  status: HostStatus | null
  games: GameInfo[]
  settings: Settings | null
  appLog: string | null
  userAgent: string
  now?: Date
  errors?: readonly DiagnosticError[]
  hostStatusAgeMs?: number | null
}

/**
 * A support report the player can copy or save: versions, connection, map and settings state, and recent
 * companion errors. Account names, sign-in state and home-folder paths are deliberately left out.
 */
export function diagnosticReport(input: DiagnosticInput): string {
  const { status, settings } = input
  const errors = input.errors ?? recentErrors
  const profileStates = status?.profileMaps.length
    ? status.profileMaps.map((each) => `${GAME_NAMES[each.game]}: ${mapLine(each.status)}`).join('; ')
    : 'none'
  return [
    `YestPlay ${input.version} (unofficial GPL fork of WestPlay 2.4.1 by YUX2004)`,
    `Generated: ${(input.now ?? new Date()).toISOString()}`,
    ...(input.games.length
      ? input.games.map(
          (game) => `Game: ${GAME_NAMES[game.kind]} ${game.version ?? 'unknown'} (${redactPrivatePaths(game.dir)})`,
        )
      : ['Game: none set up']),
    `State: ${input.state}`,
    `Host status age: ${input.hostStatusAgeMs == null ? 'never received' : `${Math.round(input.hostStatusAgeMs / 1000)} s`}`,
    `Engine: ${status?.error ? `stopped: ${redactPrivatePaths(status.error)}` : status ? 'running' : 'starting'}`,
    `Game connected: ${status?.gameConnected ? (status.game ? GAME_NAMES[status.game] : 'yes') : 'no'}`,
    `Truck supported: ${status?.truckSupported ?? 'unknown'}`,
    `Game elevated: ${status?.gameElevated ?? 'unknown'}`,
    `Screen drawing: ${status?.screenDrawing ? `yes, ${status.framesPerSecond} fps` : 'no'}`,
    `Dropped frames: ${status?.droppedTotal ?? '—'}`,
    `Settings: frame rate ${settings?.screen.frameRate ?? 'unknown'}, map fast ${settings?.map.fast ?? 'unknown'}, buildings ${settings?.map.buildings ?? 'unknown'}, roads ${settings?.map.roads ?? 'unknown'}, language ${settings?.language ?? 'automatic'}`,
    `GPU: ${status?.cabAdapter ?? '—'} (game: ${status?.gameAdapter ?? '—'}; all: ${
      status?.adapters.map((adapter) => adapter.name).join(', ') || '—'
    })`,
    `WebView2: ${status?.webviewVersion || '—'}`,
    `Map: ${status ? mapLine(status.map) : 'unknown'}`,
    `Profile maps: ${profileStates}`,
    `Map built: ${status?.mapBuilt ? new Date(status.mapBuilt * 1000).toISOString() : 'never'}`,
    `App log: ${input.appLog ? redactPrivatePaths(input.appLog) : 'not written'}`,
    `Recent companion errors: ${errors.length ? '' : 'none'}`,
    ...errors.map((error) => `- ${error.at} ${redactPrivatePaths(error.message)}`),
    `Windows: ${input.userAgent}`,
  ].join('\n')
}

/** Saves the report as a text file; the fallback when clipboard access is refused. */
export function downloadDiagnosticReport(text: string, now = new Date()): void {
  const stamp = now.toISOString().replace(/[:.]/g, '-')
  const url = URL.createObjectURL(new Blob([text], { type: 'text/plain;charset=utf-8' }))
  const link = document.createElement('a')
  link.href = url
  link.download = `yestplay-diagnostics-${stamp}.txt`
  link.click()
  window.setTimeout(() => URL.revokeObjectURL(url), 1000)
}
