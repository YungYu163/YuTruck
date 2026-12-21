import type { GameInfo, GameKind } from './setup'
import type { HostStatus, MapStatus } from './useHostStatus'
import type { Settings } from './useSettings'

/**
 * 診斷整理（第 7 批收尾，獨立重寫）。
 * 只在記憶體保留最近八項失敗，分享前遮蔽 Windows 帳戶名
 * 與家目錄；報告不含帳戶名稱、登入狀態或家目錄路徑，
 * 由玩家在「關於」頁自行複製或存檔，不會自動送出。
 */
export interface DiagnosticError {
  at: string
  message: string
}

const GAME_NAMES: Record<GameKind, string> = {
  ets2: 'Euro Truck Simulator 2',
  ats: 'American Truck Simulator',
}

const MAX_KEPT = 8
const MESSAGE_LIMIT = 500
const kept: DiagnosticError[] = []
let captureReady = false

const REDACTIONS: Array<[RegExp, string]> = [
  // 磁碟上的家目錄（含磁碟相對寫法 C:Users\... 與長路徑前綴）。
  [/(?:\\\\\?\\)?[A-Za-z]:[\\/]?Users[\\/][^\\/\r\n]+/gi, '%USERPROFILE%'],
  // 共用上的家目錄：伺服器與共用名一併遮蔽，可能指名玩家機器。
  [/(?:\\\\\?\\UNC\\|\\\\|\/\/)[^\\/\s]+(?:[\\/][^\\/\s]+)?[\\/]Users[\\/][^\\/\r\n]+/gi, '%USERPROFILE%'],
  // 路徑中任何位置的 Users 資料夾，其後一段即帳戶名。
  [/(^|[\\/\s"'(=])Users([\\/])[^\\/\r\n]+/gi, '$1Users$2<redacted>'],
  // Unix 形式家目錄。
  [/\/(?:home|Users)\/[^/\r\n]+/g, '~'],
]

export function redactPrivatePaths(text: string): string {
  return REDACTIONS.reduce((clean, [pattern, replacement]) => clean.replace(pattern, replacement), text)
}

export function recordDiagnosticError(error: unknown, at = new Date()): void {
  const raw = error instanceof Error ? `${error.name}: ${error.message}` : String(error)
  const message = redactPrivatePaths(raw).slice(0, MESSAGE_LIMIT)
  if (kept.at(-1)?.message === message) return
  kept.push({ at: at.toISOString(), message })
  if (kept.length > MAX_KEPT) kept.splice(0, kept.length - MAX_KEPT)
}

export function diagnosticErrors(): readonly DiagnosticError[] {
  return kept
}

/** 全域錯誤捕捉只安裝一次，供「關於」頁報告引用。 */
export function installDiagnosticCapture(): void {
  if (captureReady || typeof window === 'undefined') return
  captureReady = true
  window.addEventListener('error', (event) => recordDiagnosticError(event.error ?? event.message))
  window.addEventListener('unhandledrejection', (event) => recordDiagnosticError(event.reason))
}

function describeMap(map: MapStatus): string {
  if (map.state === 'building') return `building ${Math.round(map.done * 100)}% (${map.stage})`
  if (map.state === 'waitingForMemory')
    return `waiting for memory (${(map.free / 1e9).toFixed(1)} of ${(map.needed / 1e9).toFixed(1)} GB free)`
  if (map.state === 'failed') return `failed: ${redactPrivatePaths(map.error)}`
  return map.state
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

export function diagnosticReport(input: DiagnosticInput): string {
  const { status, settings } = input
  const errors = input.errors ?? kept
  const lines: string[] = [
    `YestPlay ${input.version} (unofficial GPL fork of WestPlay 2.4.1 by YUX2004)`,
    `Generated: ${(input.now ?? new Date()).toISOString()}`,
  ]
  if (input.games.length) {
    for (const game of input.games)
      lines.push(`Game: ${GAME_NAMES[game.kind]} ${game.version ?? 'unknown'} (${redactPrivatePaths(game.dir)})`)
  } else {
    lines.push('Game: none set up')
  }
  lines.push(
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
    `Map: ${status ? describeMap(status.map) : 'unknown'}`,
    `Profile maps: ${
      status?.profileMaps.length
        ? status.profileMaps.map((each) => `${GAME_NAMES[each.game]}: ${describeMap(each.status)}`).join('; ')
        : 'none'
    }`,
    `Map built: ${status?.mapBuilt ? new Date(status.mapBuilt * 1000).toISOString() : 'never'}`,
    `App log: ${input.appLog ? redactPrivatePaths(input.appLog) : 'not written'}`,
    `Recent companion errors: ${errors.length ? '' : 'none'}`,
    ...errors.map((error) => `- ${error.at} ${redactPrivatePaths(error.message)}`),
    `Windows: ${input.userAgent}`,
  )
  return lines.join('\n')
}

/** 剪貼簿被拒時的後備：把報告存成文字檔。 */
export function downloadDiagnosticReport(text: string, now = new Date()): void {
  const stamp = now.toISOString().replace(/[:.]/g, '-')
  const url = URL.createObjectURL(new Blob([text], { type: 'text/plain;charset=utf-8' }))
  const link = document.createElement('a')
  link.href = url
  link.download = `yestplay-diagnostics-${stamp}.txt`
  link.click()
  window.setTimeout(() => URL.revokeObjectURL(url), 1000)
}
