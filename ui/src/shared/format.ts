/** 星期簡寫，星期一起計（遊戲時間的第 0 天是星期一）。 */
const DAYS = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun']

const MINUTES_PER_DAY = 1440

/** 把數值摺回 [0, period) 區間，負數亦然。 */
function wrap(value: number, period: number): number {
  return ((value % period) + period) % period
}

/** 遊戲時間（分鐘）在一日之中的分鐘數；不合規格的值當作午夜。 */
function minuteOfDay(gameTime: number): number {
  return Number.isFinite(gameTime) ? wrap(Math.floor(gameTime), MINUTES_PER_DAY) : 0
}

function twoDigits(value: number): string {
  return String(value).padStart(2, '0')
}

/**
 * 駕駛室時鐘的讀法（設定 › 日期與時間）：24 小時制，或 12 小時制
 * 連時段（`period`，例如 "2:22 PM"，按語言的寫法）或不連時段
 * （側欄的 "2:22"，如 iOS 狀態列）。
 */
export interface ClockStyle {
  hours24: boolean
  period: ((time: string, afternoon: boolean) => string) | null
}

export const HOURS_24: ClockStyle = { hours24: true, period: null }

/** "14:22"，或按 `style` 以 12 小時制寫成 "2:22 PM"。 */
export function formatGameTime(gameTime: number, style: ClockStyle = HOURS_24): string {
  const minutes = minuteOfDay(gameTime)
  const hour = Math.floor(minutes / 60)
  const minute = twoDigits(minutes % 60)
  if (style.hours24) return `${twoDigits(hour)}:${minute}`
  const time = `${hour % 12 || 12}:${minute}`
  return style.period ? style.period(time, hour >= 12) : time
}

/** "Thu 14:22" */
export function formatGameClock(gameTime: number): string {
  const day = Number.isFinite(gameTime) ? wrap(Math.floor(gameTime / MINUTES_PER_DAY), 7) : 0
  return `${DAYS[day]} ${formatGameTime(gameTime)}`
}

/** "3"、"N"、"R1" */
export function formatGear(displayedGear: number): string {
  if (!Number.isFinite(displayedGear)) return 'N'
  const gear = Math.trunc(displayedGear)
  if (gear === 0) return 'N'
  return gear > 0 ? String(gear) : `R${-gear}`
}

/** 一英里與一英尺的米數。 */
const MILE = 1609.344
const FOOT = 0.3048

/**
 * 車速（米／秒，倒車為負）換算成整數 km/h；
 * `mph` 為真時換算成整數 mph（按玩家檔案的單位設定）。
 */
export function roadSpeed(speed: number, mph = false): number {
  if (!Number.isFinite(speed)) return 0
  return Math.round(Math.abs(speed) * (mph ? 3600 / MILE : 3.6))
}

/** 行程時間的說法：只說分鐘，或說小時連分鐘（"12 min"、"1:05 hrs"）。 */
export interface TimeWords {
  minutes: (minutes: number) => string
  hours: (hours: number, minutes: string) => string
}

/** 行程剩餘時間（遊戲分鐘）的顯示，如 "12 min"、"1:05 hrs"。 */
export function formatTripTime(minutes: number, words: TimeWords): string {
  const whole = Number.isFinite(minutes) ? Math.max(0, Math.round(minutes)) : 0
  if (whole < 60) return words.minutes(whole)
  return words.hours(Math.floor(whole / 60), twoDigits(whole % 60))
}

function roundTo(value: number, step: number): number {
  return Math.round(value / step) * step
}

/**
 * 距離（米，遊戲所計）的顯示，如 "850 m"、"9.4 km"、"214 km"
 * （小數點用該語言的分隔符）。近距離取至最接近的 10 米，100 米起取至最接近的 50 米。
 * 以英里計（`mph`，按玩家檔案的單位設定）時：十分之一英里以下用英尺
 * （"500 ft"，取整規則同上），其後用英里（"0.4 mi"、"9.4 mi"、"133 mi"）。
 */
export function formatTripDistance(metres: number, decimal = '.', mph = false): string {
  if (!Number.isFinite(metres) || metres < 0) metres = 0

  if (mph) {
    const feet = metres / FOOT
    if (feet < 100) return `${Math.max(0, roundTo(feet, 10))} ft`
    const roundedFeet = roundTo(feet, 50)
    if (roundedFeet < (0.1 * MILE) / FOOT) return `${roundedFeet} ft`
    const miles = Math.max(0.1, metres / MILE)
    if (miles < 9.95) return `${miles.toFixed(1).replace('.', decimal)} mi`
    return `${Math.round(miles)} mi`
  }

  if (metres < 100) return `${Math.max(0, roundTo(metres, 10))} m`
  if (metres < 975) return `${roundTo(metres, 50)} m`
  if (metres < 9950) return `${(metres / 1000).toFixed(1).replace('.', decimal)} km`
  return `${Math.round(metres / 1000)} km`
}
