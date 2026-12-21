const pad2 = (value: number): string => String(value).padStart(2, '0')

/** 把秒數寫成 YouTube 慣用的時鐘格式，例如「0:41」、「13:34」、「1:02:10」；無效值當作零。 */
export function formatClock(seconds: number): string {
  const total = Number.isFinite(seconds) ? Math.max(0, Math.floor(seconds)) : 0
  const parts = [Math.floor(total / 3600), Math.floor(total / 60) % 60, total % 60]
  const [hours, minutes, rest] = parts
  return hours > 0 ? `${hours}:${pad2(minutes)}:${pad2(rest)}` : `${minutes}:${pad2(rest)}`
}
