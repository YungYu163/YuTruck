// Cold-chain job guidance for YestPlay (GPL-3.0-or-later).
// Targets follow Zasty Reefer's published presets so the prompt and the unit agree:
// frozen -25 C, fresh meat +2 C, dairy +3 C, pears 0 C, bananas +13 C.
import type { JobInfo } from '../../../shared/host'
import { fetchWithTimeout, parseReeferStatus, type ReeferStatus } from './reeferStatus'

export type ReeferCategory = 'frozen' | 'iceCream' | 'banana' | 'pear' | 'dairy' | 'meat' | 'seafood' | 'vaccine'
export interface ReeferRequirement {
  category: ReeferCategory
  label: string
  target: number
  /** How far above target the box may be and still count as ready. */
  toleranceAbove: number
  /** How far below target is acceptable; null means colder is always fine (frozen goods). */
  toleranceBelow: number | null
}
export type ReeferStage =
  | 'needsSetup' | 'precooling' | 'ready' | 'loadedPerfect' | 'loadedWarm' | 'loadedCold' | 'loadedUnknown'

const REQUIREMENTS: Record<ReeferCategory, ReeferRequirement> = {
  frozen: { category: 'frozen', label: '冷凍貨物', target: -25, toleranceAbove: 2, toleranceBelow: null },
  iceCream: { category: 'iceCream', label: '雪糕', target: -25, toleranceAbove: 2, toleranceBelow: null },
  banana: { category: 'banana', label: '香蕉', target: 13, toleranceAbove: 2, toleranceBelow: 2 },
  pear: { category: 'pear', label: '梨', target: 0, toleranceAbove: 2, toleranceBelow: 2 },
  dairy: { category: 'dairy', label: '乳製品', target: 3, toleranceAbove: 2, toleranceBelow: 2 },
  meat: { category: 'meat', label: '新鮮肉類', target: 2, toleranceAbove: 2, toleranceBelow: 2 },
  seafood: { category: 'seafood', label: '新鮮海鮮', target: 0, toleranceAbove: 2, toleranceBelow: 2 },
  vaccine: { category: 'vaccine', label: '醫用疫苗', target: 5, toleranceAbove: 2, toleranceBelow: 2 },
}

/** Manual precool choices for the freight market, where setting a GPS
 * destination does not create an accepted job the telemetry can see. */
export const MANUAL_OPTIONS: ReadonlyArray<{ category: ReeferCategory; label: string }> = [
  { category: 'frozen', label: '冷凍貨' },
  { category: 'meat', label: '新鮮肉' },
  { category: 'dairy', label: '乳製品' },
  { category: 'seafood', label: '海鮮／梨' },
  { category: 'banana', label: '香蕉' },
  { category: 'vaccine', label: '醫用疫苗' },
]
export function requirementForCategory(category: string | null | undefined): ReeferRequirement | null {
  return category && category in REQUIREMENTS ? REQUIREMENTS[category as ReeferCategory] : null
}
export function manualLabel(category: ReeferCategory): string {
  return MANUAL_OPTIONS.find((o) => o.category === category)?.label ?? REQUIREMENTS[category].label
}
/** An accepted cold-chain job always wins over a manual selection. */
export function activeRequirement(
  job: JobInfo | null | undefined,
  manualCategory: string | null | undefined,
): { req: ReeferRequirement; source: 'job' | 'manual' } | null {
  const jobReq = job?.active ? requirementForCargo(job.cargo) : null
  if (jobReq) return { req: jobReq, source: 'job' }
  const manualReq = requirementForCategory(manualCategory)
  return manualReq ? { req: manualReq, source: 'manual' } : null
}

// Shelf-stable lookalikes must not trigger a cold-chain prompt.
const EXCLUDED = [
  'canned', 'powdered milk', 'milk powder', 'uht', 'dried', 'dehydrated', 'pet food',
  '罐頭', '罐头', '奶粉', '常溫', '常温', '乾燥', '干燥', '脫水', '脱水', '寵物食品', '宠物食品',
]
// Order matters: frozen meat is frozen, ice cream is not dairy, bananas/pears beat generic fruit.
const RULES: ReadonlyArray<readonly [ReeferCategory, readonly string[]]> = [
  ['vaccine', ['vaccine', '疫苗']],
  ['iceCream', ['ice cream', 'ice-cream', '雪糕', '冰淇淋', '冰激凌']],
  ['frozen', ['frozen', '冷凍', '冷冻', '急凍', '急冻']],
  ['banana', ['banana', '香蕉']],
  ['pear', ['pear', '梨']],
  ['seafood', ['seafood', 'fresh fish', 'salmon', 'shrimp', 'prawn', '海鮮', '海鲜', '鮮魚', '鲜鱼', '鮭魚', '鲑鱼', '三文魚', '三文鱼', '魚', '鱼', '蝦', '虾']],
  ['meat', ['meat', 'beef', 'pork', 'chicken', 'lamb', 'sausage', '肉類', '肉类', '牛肉', '豬肉', '猪肉', '雞肉', '鸡肉', '羊肉', '香腸', '香肠']],
  ['dairy', ['dairy', 'milk', 'cheese', 'yogurt', 'yoghurt', 'butter', 'cream', '牛奶', '乳製品', '乳制品', '芝士', '乳酪', '酸奶', '奶油', '忌廉']],
]

export function requirementForCargo(cargo: string | null | undefined): ReeferRequirement | null {
  if (!cargo) return null
  const text = cargo.toLowerCase()
  if (EXCLUDED.some((word) => text.includes(word))) return null
  for (const [category, words] of RULES) {
    if (words.some((word) => text.includes(word))) return REQUIREMENTS[category]
  }
  return null
}

export function jobKey(job: JobInfo): string {
  return [job.cargo, job.sourceCity, job.sourceCompany, job.destinationCity, job.destinationCompany, job.deliveryTime]
    .join('|')
    .toLowerCase()
}

export function isBoxReady(box: number, req: ReeferRequirement): boolean {
  if (box > req.target + req.toleranceAbove) return false
  if (req.toleranceBelow !== null && box < req.target - req.toleranceBelow) return false
  return true
}
export function isSetpointReady(setpoint: number, req: ReeferRequirement): boolean {
  return Math.abs(setpoint - req.target) <= 0.5
}
export function isUnitOff(status: ReeferStatus | null): boolean {
  return !status || status.state === 'off' || status.state === 'stopped'
}

export function reeferStage(job: JobInfo, req: ReeferRequirement, status: ReeferStatus | null): ReeferStage {
  if (job.cargoLoaded) {
    if (!status) return 'loadedUnknown'
    if (status.box > req.target + req.toleranceAbove) return 'loadedWarm'
    if (req.toleranceBelow !== null && status.box < req.target - req.toleranceBelow) return 'loadedCold'
    return 'loadedPerfect'
  }
  if (isUnitOff(status) || !isSetpointReady(status!.setpoint, req)) return 'needsSetup'
  return isBoxReady(status!.box, req) ? 'ready' : 'precooling'
}

export const STAGE_LABEL: Record<ReeferStage, string> = {
  needsSetup: '待設定預冷',
  precooling: '預冷中',
  ready: '已達標，可裝貨',
  loadedPerfect: '完美溫度，貨物已順利裝載',
  loadedWarm: '已裝貨，但箱溫偏高',
  loadedCold: '已裝貨，但箱溫偏低',
  loadedUnknown: '已裝貨，未能讀取冷機溫度',
}

export interface ReeferHud {
  /** The one thing to do now, in a few words. */
  instruction: string
  /** Steps finished, 0..4 (power, precool, setpoint, box ready). */
  done: number
  ready: boolean
}

const fmt = (n: number) => `${Number.isInteger(n) ? n : n.toFixed(1)}°C`
/** A target with its sign, as the HUD shows it: +2°C, -25°C, 0°C. */
export const fmtTarget = (n: number) => `${n > 0 ? '+' : ''}${fmt(n)}`

/**
 * The minimal HUD state: no one-tap automation and no checklist — just the
 * next manual action and how many of the four steps are done. The player
 * presses power, precool and the temperature buttons themselves.
 * `precoolPressed` is remembered by the app (Zasty reports no distinct
 * precool state); reaching the setpoint or a ready box also counts it done.
 */
export function reeferHud(
  req: ReeferRequirement,
  status: ReeferStatus | null,
  precoolPressed = false,
): ReeferHud {
  if (!status) return { instruction: '未連接 Zasty', done: 0, ready: false }
  const powerDone = !isUnitOff(status)
  const setpointDone = isSetpointReady(status.setpoint, req)
  const boxDone = isBoxReady(status.box, req)
  const precoolDone = powerDone && (precoolPressed || setpointDone || boxDone)
  const done = [powerDone, precoolDone, setpointDone, boxDone].filter(Boolean).length
  if (!powerDone) return { instruction: '按「電源」開機', done, ready: false }
  if (!precoolDone) return { instruction: '按「預冷」', done, ready: false }
  if (!setpointDone) {
    const diff = Math.abs(status.setpoint - req.target)
    const button = status.setpoint > req.target ? '− 降溫' : '+ 升溫'
    return { instruction: `按「${button}」· 還差 ${fmt(diff)}`, done, ready: false }
  }
  if (!boxDone) return { instruction: `箱溫 ${fmt(status.box)}，預冷中…`, done, ready: false }
  return { instruction: '已達標，可以裝貨', done, ready: true }
}

const BASE = 'http://localhost:25560'
export async function readReeferStatus(): Promise<ReeferStatus | null> {
  try {
    const r = await fetchWithTimeout(`${BASE}/status`)
    return r.ok ? parseReeferStatus(await r.json()) : null
  } catch {
    return null
  }
}
