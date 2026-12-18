import { describe, expect, it } from 'vitest'
import type { JobInfo } from '../../../shared/host'
import type { ReeferStatus } from './reeferStatus'
import {
  MANUAL_OPTIONS, activeRequirement, fmtTarget, isBoxReady, jobKey, reeferHud, reeferStage,
  requirementForCargo, requirementForCategory,
} from './reeferJob'

const job = (patch: Partial<JobInfo> = {}): JobInfo => ({
  active: true, cargoLoaded: false, special: false, cargo: 'Frozen Meat', cargoMass: 1000,
  sourceCity: 'Berlin', sourceCompany: 'Euro Acres', destinationCity: 'Munich',
  destinationCompany: 'Tradeaux', deliveryTime: 5000, plannedDistanceKm: 500, income: 9000,
  ...patch,
})
const status = (patch: Partial<ReeferStatus> = {}): ReeferStatus => ({
  box: 10, setpoint: 10, ambient: 20, state: 'high', ...patch,
})

describe('requirementForCargo', () => {
  it('maps Zasty preset categories', () => {
    expect(requirementForCargo('Frozen Vegetables')?.target).toBe(-25)
    expect(requirementForCargo('Ice Cream')?.target).toBe(-25)
    expect(requirementForCargo('Meat')?.target).toBe(2)
    expect(requirementForCargo('Milk')?.target).toBe(3)
    expect(requirementForCargo('Pears')?.target).toBe(0)
    expect(requirementForCargo('Bananas')?.target).toBe(13)
  })
  it('prioritises frozen and ice cream over meat and dairy', () => {
    expect(requirementForCargo('Frozen Meat')?.category).toBe('frozen')
    expect(requirementForCargo('冷凍牛肉')?.target).toBe(-25)
    expect(requirementForCargo('雪糕')?.category).toBe('iceCream')
    expect(requirementForCargo('新鮮肉類')?.target).toBe(2)
    expect(requirementForCargo('香蕉')?.target).toBe(13)
    expect(requirementForCargo('煙燻鮭魚')?.target).toBe(0)
    expect(requirementForCargo('Smoked Salmon')?.category).toBe('seafood')
  })
  it('rejects shelf-stable lookalikes and ordinary cargo', () => {
    expect(requirementForCargo('Canned Meat')).toBeNull()
    expect(requirementForCargo('奶粉')).toBeNull()
    expect(requirementForCargo('罐頭魚')).toBeNull()
    expect(requirementForCargo('Cars')).toBeNull()
    expect(requirementForCargo('')).toBeNull()
  })
})

describe('stages and tolerance', () => {
  const frozen = requirementForCargo('Frozen Meat')!
  const meat = requirementForCargo('Meat')!
  it('frozen only has an upper bound', () => {
    expect(isBoxReady(-30, frozen)).toBe(true)
    expect(isBoxReady(-23, frozen)).toBe(true)
    expect(isBoxReady(-20, frozen)).toBe(false)
  })
  it('chilled has a band', () => {
    expect(isBoxReady(4, meat)).toBe(true)
    expect(isBoxReady(-1, meat)).toBe(false)
    expect(isBoxReady(6, meat)).toBe(false)
  })
  it('walks needsSetup -> precooling -> ready -> loaded', () => {
    expect(reeferStage(job(), frozen, null)).toBe('needsSetup')
    expect(reeferStage(job(), frozen, status({ state: 'off', setpoint: -25 }))).toBe('needsSetup')
    expect(reeferStage(job(), frozen, status({ setpoint: -25, box: -10 }))).toBe('precooling')
    expect(reeferStage(job(), frozen, status({ setpoint: -25, box: -24 }))).toBe('ready')
    expect(reeferStage(job({ cargoLoaded: true }), frozen, status({ box: -24 }))).toBe('loadedPerfect')
    expect(reeferStage(job({ cargoLoaded: true }), frozen, status({ box: -10 }))).toBe('loadedWarm')
    expect(reeferStage(job({ cargoLoaded: true, cargo: 'Meat' }), meat, status({ box: -4 }))).toBe('loadedCold')
  })
  it('job key is stable and distinguishes jobs', () => {
    expect(jobKey(job())).toBe(jobKey(job()))
    expect(jobKey(job())).not.toBe(jobKey(job({ deliveryTime: 6000 })))
  })
})

describe('reeferHud (minimal capsule)', () => {
  const frozen = requirementForCargo('Frozen Meat')!
  const meat = requirementForCargo('Meat')!
  it('shows signed targets', () => {
    expect(fmtTarget(2)).toBe('+2°C')
    expect(fmtTarget(-25)).toBe('-25°C')
    expect(fmtTarget(0)).toBe('0°C')
  })
  it('one instruction at a time: power, precool, adjust, wait, ready', () => {
    expect(reeferHud(frozen, null)).toEqual({ instruction: '未連接 Zasty', done: 0, ready: false })
    expect(reeferHud(frozen, status({ state: 'off', setpoint: 10, box: 18 })))
      .toEqual({ instruction: '按「電源」開機', done: 0, ready: false })
    expect(reeferHud(frozen, status({ state: 'high', setpoint: 10, box: 18 })))
      .toEqual({ instruction: '按「預冷」', done: 1, ready: false })
    expect(reeferHud(frozen, status({ state: 'high', setpoint: -19, box: 0 }), true))
      .toEqual({ instruction: '按「− 降溫」· 還差 6°C', done: 2, ready: false })
    expect(reeferHud(meat, status({ state: 'low', setpoint: -4, box: -2 }), true).instruction)
      .toBe('按「+ 升溫」· 還差 6°C')
    expect(reeferHud(frozen, status({ state: 'high', setpoint: -25, box: 5.2 })))
      .toEqual({ instruction: '箱溫 5.2°C，預冷中…', done: 3, ready: false })
    expect(reeferHud(frozen, status({ state: 'high', setpoint: -25, box: -24 }), true))
      .toEqual({ instruction: '已達標，可以裝貨', done: 4, ready: true })
  })
})

describe('manual cargo precool', () => {
  it('offers the six manual choices with their targets', () => {
    expect(MANUAL_OPTIONS.map((o) => [o.label, requirementForCategory(o.category)?.target])).toEqual([
      ['冷凍貨', -25], ['新鮮肉', 2], ['乳製品', 3], ['海鮮／梨', 0], ['香蕉', 13], ['醫用疫苗', 5],
    ])
    expect(requirementForCategory('bogus')).toBeNull()
    expect(requirementForCategory(null)).toBeNull()
  })
  it('recognises vaccine cargo automatically too', () => {
    expect(requirementForCargo('醫用疫苗')?.target).toBe(5)
    expect(requirementForCargo('Vaccines')?.category).toBe('vaccine')
  })
  it('accepted job wins over manual; manual fills the freight-market gap', () => {
    expect(activeRequirement(job({ cargo: '牛肉' }), 'banana'))
      .toEqual({ req: requirementForCargo('牛肉'), source: 'job' })
    expect(activeRequirement(job({ active: false, cargo: '牛肉' }), 'meat')?.source).toBe('manual')
    expect(activeRequirement(null, 'meat')?.req.target).toBe(2)
    expect(activeRequirement(job({ cargo: 'Cars' }), null)).toBeNull()
    expect(activeRequirement(null, null)).toBeNull()
  })
})
