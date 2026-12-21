import { type ClockStyle, formatGameTime, formatTripDistance, formatTripTime, HOURS_24 } from '../../shared/format'
import { cabClock, type JobInfo, type Telemetry } from '../../shared/host'
import { labelLines } from '../maps/labels'
import type { MapLabel } from '../maps/mapData'
import { metresBetween, toLngLat } from '../maps/projection'
import type { Point } from '../maps/route'
import type { Strings } from '../state/strings'

/**
 * Everything the dashboard's destination widget needs for one frame: a small
 * heading saying what kind of stop this is, the place itself, an optional
 * line under it, a detail line, and whether the delivery is running late.
 *
 * The stop comes from the current job when there is one (the pickup before
 * loading, the delivery afterwards, with company and city names as the game
 * reports them). Without a job it falls back to the end of the game's route,
 * named after the closest city on the map. With neither, there is no view.
 */
export interface DestinationView {
  /** Heading word, e.g. the localised "Delivery", "Pickup" or "Destination". */
  kicker: string
  title: string
  /** City shown beneath a company title; `null` when the title stands alone. */
  subtitle: string | null
  /** Deadline/arrival plus distance, or the cargo line at pickup. */
  detail: string
  /** True once the delivery deadline is missed or projected to be missed. */
  late: boolean
}

const MINUTES_PER_DAY = 1440

/** Whole days elapsed at a game timestamp (minutes since the epoch Monday). */
function dayNumber(minutes: number): number {
  return Math.floor(minutes / MINUTES_PER_DAY)
}

/**
 * Render a deadline as a clock time, prefixed with its weekday (day 0 of the
 * game calendar is a Monday) unless it falls on the same day as `now`.
 * Non-finite inputs degrade to the bare formatted time.
 */
export function formatDeadline(
  deadline: number,
  now: number,
  days: readonly string[],
  style: ClockStyle = HOURS_24,
): string {
  const time = formatGameTime(deadline, style)
  if (!Number.isFinite(deadline) || !Number.isFinite(now)) return time
  if (dayNumber(deadline) === dayNumber(now)) return time
  const weekday = ((dayNumber(deadline) % 7) + 7) % 7
  const dayName = days[weekday] ?? ''
  return `${dayName} ${time}`.trim()
}

/**
 * Name of the city label closest to a point given in game metres, spelled
 * the way the map itself spells it. Non-city labels are ignored, the first
 * label wins an exact tie, and the result is `null` when no city is known.
 */
export function nearestCity(at: Point, labels: readonly MapLabel[]): string | null {
  const target = toLngLat(at[0], at[1])
  let closest: MapLabel | null = null
  let closestDistance = Number.POSITIVE_INFINITY
  for (const label of labels) {
    if (label.kind !== 'city') continue
    const distance = metresBetween(target, label.at)
    if (closest === null || distance < closestDistance) {
      closest = label
      closestDistance = distance
    }
  }
  if (closest === null) return null
  return labelLines(closest.name, closest.localized).first
}

/** A finite, strictly positive reading, or `null` when the value is unusable. */
function positiveOrNull(value: number | undefined): number | null {
  return value !== undefined && Number.isFinite(value) && value > 0 ? value : null
}

/** Company over city when both are known; otherwise the city alone. */
function placeLines(company: string, city: string): { title: string; subtitle: string | null } {
  return company ? { title: company, subtitle: city } : { title: city, subtitle: null }
}

interface RouteFigures {
  /** Metres of route remaining, when navigation reports a usable figure. */
  metresLeft: number | null
  /** Minutes of route remaining, when navigation reports a usable figure. */
  minutesLeft: number | null
}

function routeFigures(telemetry: Telemetry | null): RouteFigures {
  const metresLeft = positiveOrNull(telemetry?.navigationDistance)
  const rawSeconds = telemetry?.navigationTime
  const minutesLeft =
    rawSeconds !== undefined && Number.isFinite(rawSeconds) && rawSeconds >= 0 ? rawSeconds / 60 : null
  return { metresLeft, minutesLeft }
}

/** Pickup face: where to collect, and what is waiting there. */
function pickupView(job: JobInfo, text: Strings): DestinationView {
  const massKg = positiveOrNull(job.cargoMass) ?? 0
  const tonnes = (massKg / 1000).toFixed(1).replace('.', text.decimal)
  const cargoLine = job.cargo ? `${job.cargo} · ${tonnes} t` : `${tonnes} t`
  return {
    kicker: text.pickup,
    ...placeLines(job.sourceCompany, job.sourceCity),
    detail: cargoLine,
    late: false,
  }
}

interface DeliveryContext {
  /** The player's own game time; lateness is judged against this. */
  now: number
  /** Cab clock reading; displayed times follow this (Convoy/time-zone aware). */
  cab: number
  route: RouteFigures
  text: Strings
  clock: ClockStyle
  mph: boolean
}

/** Delivery face: where the load goes, by when, and how far is left. */
function deliveryView(job: JobInfo, ctx: DeliveryContext): DestinationView {
  const { now, cab, route, text, clock, mph } = ctx

  const plannedKm = positiveOrNull(job.plannedDistanceKm) ?? 0
  let distance: string
  if (route.metresLeft !== null) {
    distance = formatTripDistance(route.metresLeft, text.decimal, mph)
  } else if (mph) {
    distance = `${Math.round((plannedKm * 1000) / 1609.344)} mi`
  } else {
    distance = `${plannedKm} km`
  }

  const hasDeadline = job.deliveryTime > 0
  // Minutes to spare at the current ETA; negative means the load will be
  // late even though the deadline itself has not passed yet, which is worth
  // warning about while there is still time to hurry.
  const slack =
    hasDeadline && route.metresLeft !== null && route.minutesLeft !== null
      ? job.deliveryTime - (now + route.minutesLeft)
      : null
  const late = hasDeadline && (now > job.deliveryTime || (slack !== null && slack < 0))

  let deadlineText: string | null = null
  if (hasDeadline) {
    if (!late) {
      // Shift the deadline onto the cab clock so it reads in the same frame
      // as the "today" it is compared against.
      const shown = formatDeadline(job.deliveryTime + (cab - now), cab, text.days, clock)
      deadlineText = text.arriveBy(shown)
    } else if (slack !== null && slack < 0 && now <= job.deliveryTime) {
      deadlineText = `${text.late} ${formatTripTime(-slack, text)}`
    } else {
      deadlineText = text.late
    }
  }

  return {
    kicker: text.delivery,
    ...placeLines(job.destinationCompany, job.destinationCity),
    detail: deadlineText ? `${deadlineText} · ${distance}` : distance,
    late,
  }
}

/**
 * Build the destination widget's view for the current frame, or `null` when
 * there is nothing to head towards. See {@link DestinationView} for the
 * job-versus-route precedence.
 */
export function destinationView(
  job: JobInfo | null,
  routeEnd: Point | null,
  telemetry: Telemetry | null,
  labels: readonly MapLabel[],
  text: Strings,
  clockShift: number,
  clock: ClockStyle = HOURS_24,
  mph = false,
): DestinationView | null {
  const now = telemetry && Number.isFinite(telemetry.gameTime) ? telemetry.gameTime : 0
  const cabRaw = telemetry ? cabClock(telemetry, clockShift) : 0
  const cab = Number.isFinite(cabRaw) ? cabRaw : now
  const route = routeFigures(telemetry)

  if (job) {
    return job.cargoLoaded ? deliveryView(job, { now, cab, route, text, clock, mph }) : pickupView(job, text)
  }

  if (routeEnd && telemetry && route.metresLeft !== null && route.minutesLeft !== null) {
    const arrival = formatDeadline(Math.round(cab + route.minutesLeft), cab, text.days, clock)
    return {
      kicker: text.destination,
      title: nearestCity(routeEnd, labels) ?? text.mapPoint,
      subtitle: null,
      detail: `${arrival} ${text.arrival} · ${formatTripTime(route.minutesLeft, text)}`,
      late: false,
    }
  }

  return null
}
