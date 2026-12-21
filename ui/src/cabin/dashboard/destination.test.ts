import { describe, expect, it } from 'vitest'
import { cabClock, type JobInfo, type Telemetry } from '../../shared/host'
import type { MapLabel } from '../maps/mapData'
import { stringsFor } from '../state/strings'
import { destinationView, formatDeadline, nearestCity } from './destination'

const en = stringsFor('en_gb')
// Day 3 of the game week (Thursday), 14:00.
const NOW = 3 * 1440 + 14 * 60
const driving = { gameTime: NOW, navigationDistance: 214_000, navigationTime: 3 * 3600 } as Telemetry

const loadedJob: JobInfo = {
  active: true,
  cargoLoaded: true,
  special: false,
  cargo: 'Tomatoes',
  cargoMass: 18_400,
  sourceCity: 'Bari',
  sourceCompany: 'Agrominta',
  destinationCity: 'Kraków',
  destinationCompany: 'Wielton',
  deliveryTime: NOW + 4 * 60 + 40,
  plannedDistanceKm: 1480,
  income: 52_000,
}

// City label `x` game-metres east of the origin (longitude scaled to match).
function cityAt(name: string, x: number, localized?: string): MapLabel {
  return { name, localized, kind: 'city', at: [x / 111_319.490_793_273_57, 0], population: 1 }
}

describe('destinationView with a loaded job', () => {
  it('shows company, city, deadline and remaining distance', () => {
    expect(destinationView(loadedJob, null, driving, [], en, 0)).toEqual({
      kicker: 'Delivery',
      title: 'Wielton',
      subtitle: 'Kraków',
      detail: 'Arrive by 18:40 · 214 km',
      late: false,
    })
  })

  it('reads the clock of a Convoy session but judges lateness by own time', () => {
    // Own 14:00 is 01:11 next day in the session (offset 11 h 11 min).
    const convoy = { ...driving, multiplayerTimeOffset: 11 * 60 + 11 }
    expect(cabClock(convoy, 0)).toBe(NOW + 671)
    expect(destinationView(loadedJob, null, convoy, [], en, 0)?.detail).toBe('Arrive by 05:51 · 214 km')
    expect(destinationView({ ...loadedJob, deliveryTime: NOW - 10 }, null, convoy, [], en, 0)?.late).toBe(true)
    // Route arrival three hours on, by the session clock.
    expect(destinationView(null, [0, 0], convoy, [cityAt('Bari', 0)], en, 0)?.detail).toBe('04:11 arrival · 3:00 hrs')
    // No session offset reported: the game's own time stands.
    expect(cabClock(driving, 0)).toBe(NOW)
  })

  it('reads the clock of the time zone the truck is in', () => {
    // One hour ahead (e.g. Finland with game time zones enabled).
    expect(cabClock(driving, 60)).toBe(NOW + 60)
    expect(destinationView(loadedJob, null, driving, [], en, 60)?.detail).toBe('Arrive by 19:40 · 214 km')
    expect(destinationView({ ...loadedJob, deliveryTime: NOW - 10 }, null, driving, [], en, 60)?.late).toBe(true)
    expect(destinationView(null, [0, 0], driving, [cityAt('Bari', 0)], en, 60)?.detail).toBe('18:00 arrival · 3:00 hrs')
  })

  it('names the weekday for another day and flags a passed deadline', () => {
    expect(destinationView({ ...loadedJob, deliveryTime: NOW + 1440 }, null, driving, [], en, 0)?.detail).toBe(
      'Arrive by Fri 14:00 · 214 km',
    )
    const overdue = destinationView({ ...loadedJob, deliveryTime: NOW - 10 }, null, driving, [], en, 0)
    expect(overdue?.detail).toBe('Late · 214 km')
    expect(overdue?.late).toBe(true)
  })

  it('warns early when the ETA already overshoots the deadline', () => {
    // Deadline in 2 h 35 min, three hours of driving left: 25 min over.
    const projected = destinationView({ ...loadedJob, deliveryTime: NOW + 155 }, null, driving, [], en, 0)
    expect(projected?.late).toBe(true)
    expect(projected?.detail).toBe('Late 25 min · 214 km')
    // Arriving exactly on the deadline is fine.
    expect(destinationView({ ...loadedJob, deliveryTime: NOW + 180 }, null, driving, [], en, 0)?.late).toBe(false)
    // Without a route there is nothing to project from.
    expect(
      destinationView({ ...loadedJob, deliveryTime: NOW + 155 }, null, { ...driving, navigationDistance: 0 }, [], en, 0)
        ?.late,
    ).toBe(false)
  })

  it('titles a special transport by its city alone', () => {
    const special = { ...loadedJob, special: true, destinationCompany: '' }
    expect(destinationView(special, null, driving, [], en, 0)).toMatchObject({ title: 'Kraków', subtitle: null })
  })
})

describe('destinationView before loading and without a job', () => {
  it('shows the pickup place with cargo and tonnage', () => {
    expect(destinationView({ ...loadedJob, cargoLoaded: false }, null, driving, [], en, 0)).toEqual({
      kicker: 'Pickup',
      title: 'Agrominta',
      subtitle: 'Bari',
      detail: 'Tomatoes · 18.4 t',
      late: false,
    })
  })

  it('names a bare route end after its nearest city', () => {
    const view = destinationView(null, [900, 0], driving, [cityAt('Bari', 1000), cityAt('Taranto', 5000)], en, 0)
    expect(view).toMatchObject({ kicker: 'Destination', title: 'Bari' })
    expect(view?.detail).toBe('17:00 arrival · 3:00 hrs')
  })

  it('shows nothing when there is neither job nor route', () => {
    expect(destinationView(null, null, { ...driving, navigationDistance: 0 }, [], en, 0)).toBeNull()
  })
})

describe('formatDeadline and nearestCity', () => {
  it('adds the weekday only when the deadline is not today', () => {
    expect(formatDeadline(NOW + 60, NOW, en.days)).toBe('15:00')
    expect(formatDeadline(NOW + 2 * 1440, NOW, stringsFor('tr_tr').days)).toBe('Cmt 14:00')
    // 12-hour clock, each language's own period markers.
    const twelveHour = (language: string) => ({ hours24: false, period: stringsFor(language).timeOfDay })
    expect(formatDeadline(NOW + 60, NOW, en.days, twelveHour('en_gb'))).toBe('3:00 PM')
    expect(formatDeadline(NOW + 2 * 1440 - 4 * 60, NOW, stringsFor('tr_tr').days, twelveHour('tr_tr'))).toBe(
      'Cmt ÖÖ 10:00',
    )
  })

  it('picks the closest city under the name the map displays', () => {
    expect(nearestCity([4000, 0], [cityAt('Bari', 1000), cityAt('Τάραντας', 5000, 'Taranto')])).toBe('Τάραντας')
    expect(nearestCity([0, 0], [])).toBeNull()
  })
})

describe('destinationView with invalid numbers', () => {
  it('never prints an undefined weekday', () => {
    expect(formatDeadline(-60, 0, en.days)).toBe('Sun 23:00')
    expect(formatDeadline(Number.NaN, NOW, en.days)).toBe('00:00')
  })

  it('does not project lateness or arrival from a NaN route time', () => {
    const broken = { ...driving, navigationTime: Number.NaN }
    const view = destinationView({ ...loadedJob, deliveryTime: NOW + 155 }, null, broken, [], en, 0)
    expect(view?.late).toBe(false)
    expect(view?.detail).not.toContain('NaN')
    expect(destinationView(null, [0, 0], broken, [cityAt('Bari', 0)], en, 0)).toBeNull()
  })

  it('renders invalid job figures as zero rather than NaN', () => {
    const pickup = destinationView(
      { ...loadedJob, cargoLoaded: false, cargoMass: Number.NaN },
      null,
      driving,
      [],
      en,
      0,
    )
    expect(pickup?.detail).toBe('Tomatoes · 0.0 t')
    const noRoute = destinationView(
      { ...loadedJob, plannedDistanceKm: Number.NaN },
      null,
      { ...driving, navigationDistance: 0 },
      [],
      en,
      0,
    )
    expect(noRoute?.detail).toContain('0 km')
  })
})
