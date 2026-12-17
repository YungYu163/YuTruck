import { useEffect, useState } from 'react'
import { create } from 'zustand'
import { isInHost } from '../../shared/host'
import { loadSeaTiles, seaTilesUrl } from './seaTiles'

/**
 * The map the Maps app draws, built from the player's own game files (crates/mapdata, built by the app for the
 * profile they play: crates/host maps.rs): vector tiles, and a small manifest with their zooms and bounds,
 * where the map starts, and the place names.
 *
 * In WestPlay the host names the map's folder (`map` messages), served at `https://westplay.maps/`; it names
 * another when the player plays another profile (another map, other map mods), and none until a map is built.
 * A plain browser (development) has the map exported into public/dev-map/ (git-ignored, never shipped).
 */
const DEV_MAP = '/dev-map'
const MAPS = 'https://westplay.maps'

export interface MapLabel {
  /** The place's own name, in its own language and script. */
  name: string
  /** Its name in the player's language (the game's), when that's different. */
  localized?: string
  kind: string
  /** lng, lat */
  at: [number, number]
  /** How many people live there: bigger places' names win when they'd overlap (0: none given). */
  population: number
}

export interface MapData {
  /** The tiles' address, with {z}/{x}/{y}. */
  tiles: string
  /** The surfaces' tiles' address, with {z}/{x}/{y}: the roads and what's beside them from close by (crates/mapdata
   * surface); `null` on a map built before them. */
  surfaces: string | null
  /** The folder of the roads at their real heights (raisedRoads.ts): `null` on a map built before them. */
  raised: string | null
  /** The folder of the buildings in their real shapes (buildingMeshes.ts): `null` on a map built before them. */
  meshes: string | null
  /** The road number signs' sprite sheet (its address without `.png`/`.json`), `null` without one. */
  signs: string | null
  minzoom: number
  maxzoom: number
  /** west, south, east, north */
  bounds: [number, number, number, number]
  /** The game's own picture of its world (ATS's North America; crates/mapdata world_picture.rs): a GeoJSON file's
   * address (its sea), where it lies, and where its land is cut off (each west, south, east, north; a side `null`
   * where it isn't: the sea runs on); `null`: the sea all round the map (ETS2's world lies in the sea). */
  world: {
    url: string
    bounds: [number, number, number, number]
    cut: [number | null, number | null, number | null, number | null]
  } | null
  /** Where the map starts (lng, lat), for when there is no truck to follow. */
  centre: [number, number]
  labels: MapLabel[]
  /** Where the player can be routed (places.ts): the file's address, `null` without one. */
  places: string | null
  /** Which country each part of the map is in, and their time zones (state/timeZone.ts): the file's address,
   * `null` without one (a map built before WestPlay read them). */
  countries: string | null
  /** The game's map scale between cities (its world this much smaller than the distances its GPS gives): the
   * map's own (ETS2's 19, ATS's 20), ETS2's for a map built before WestPlay read it. */
  scale: number
}

/** How far past the map's edges the camera may go, degrees (about 111 km each, a screen and a half from the widest
 * zoom): the open sea goes on past the map, but not for ever. */
const SEA_REACH = 1

/**
 * Where the camera may go (west, south, east, north): `SEA_REACH` past the map's edges, and never past where the game's
 * picture of its world has its land cut off (ATS's: Canada's north, Mexico's south, the east; crates/mapdata
 * world_picture.rs `cut`), as nothing is known beyond it (owner 2026-11-04: what was drawn there ran out as land for
 * ever).
 */
export function cameraBounds(data: Pick<MapData, 'bounds' | 'world'>): [[number, number], [number, number]] {
  const [west, south, east, north] = data.bounds
  const [cutWest, cutSouth, cutEast, cutNorth] = data.world?.cut ?? [null, null, null, null]
  return [
    [Math.max(west - SEA_REACH, cutWest ?? -Infinity), Math.max(south - SEA_REACH, cutSouth ?? -Infinity)],
    [Math.min(east + SEA_REACH, cutEast ?? Infinity), Math.min(north + SEA_REACH, cutNorth ?? Infinity)],
  ]
}

/** ETS2's map scale between cities: a map's before WestPlay read its own. */
const ETS2_SCALE = 19

/** Where the map is: its folder's address (absolute: MapLibre fetches tiles from its worker), and which
 * build of it (a map built again keeps its folder); `null`: no map, `undefined`: not known yet (the host
 * hasn't said). */
const useMapFolder = create<{ base: string | null | undefined; built: number | null }>()(() => ({
  base: firstBase(),
  built: null,
}))

/** In WestPlay, not known until the host says; in a browser, the development map; elsewhere (tests), none. */
function firstBase(): string | null | undefined {
  if (typeof window === 'undefined') return null
  return isInHost() ? undefined : `${location.origin}${DEV_MAP}`
}

/** The host names the map's folder in its maps, and when it was built (`null`: none). */
export function receiveMapFolder(folder: string | null, built: number | null): void {
  useMapFolder.setState({ base: folder ? `${MAPS}/${encodeURIComponent(folder)}` : null, built })
}

/** The onboarding's demo names the map's address itself (served by the companion, not the host). */
export function showMapAt(base: string | null, built: number | null): void {
  useMapFolder.setState({ base, built })
}

const loading = new Map<string, Promise<MapData | null>>()

const finitePair = (value: unknown): value is [number, number] =>
  Array.isArray(value) && value.length === 2 && value.every((each) => Number.isFinite(each))
const finiteQuad = (value: unknown): value is [number, number, number, number] =>
  Array.isArray(value) && value.length === 4 && value.every((each) => Number.isFinite(each))

/** A manifest with the fields the map cannot draw without; anything else is a failed load, not a crash.
 * Optional fields, when present, must be of the shape the map code reads them as: a half-written
 * manifest (the builder still writing it) must fail the load and be retried, not crash a screen
 * that trusts `labels` to be a list or `scale` to divide by. */
// eslint-disable-next-line @typescript-eslint/no-explicit-any
export function validManifest(manifest: any): boolean {
  if (manifest === null || typeof manifest !== 'object') return false
  const name = (value: unknown) => value === undefined || value === null || (typeof value === 'string' && value !== '')
  const world = manifest.world
  return (
    Number.isFinite(manifest.minzoom) &&
    Number.isFinite(manifest.maxzoom) &&
    manifest.minzoom >= 0 &&
    manifest.maxzoom >= manifest.minzoom &&
    manifest.maxzoom <= 30 &&
    finiteQuad(manifest.bounds) &&
    manifest.bounds[0] < manifest.bounds[2] &&
    manifest.bounds[1] < manifest.bounds[3] &&
    Math.abs(manifest.bounds[0]) <= 180 &&
    Math.abs(manifest.bounds[2]) <= 180 &&
    Math.abs(manifest.bounds[1]) <= 90 &&
    Math.abs(manifest.bounds[3]) <= 90 &&
    finitePair(manifest.centre) &&
    Math.abs(manifest.centre[0]) <= 180 &&
    Math.abs(manifest.centre[1]) <= 90 &&
    (manifest.labels === undefined || Array.isArray(manifest.labels)) &&
    (manifest.scale === undefined || (Number.isFinite(manifest.scale) && manifest.scale > 0)) &&
    name(manifest.tiles) &&
    name(manifest.surfaces) &&
    name(manifest.meshes) &&
    name(manifest.signs) &&
    name(manifest.places) &&
    name(manifest.countries) &&
    name(manifest.seaTiles) &&
    (world === undefined ||
      world === null ||
      (typeof world === 'object' &&
        typeof world.file === 'string' &&
        finiteQuad(world.bounds) &&
        (world.cut === undefined ||
          (Array.isArray(world.cut) &&
            world.cut.length === 4 &&
            world.cut.every((side: unknown) => side === null || Number.isFinite(side))))))
  )
}

/** The map at `base`, each build of it loaded once. */
function load(base: string, built: number | null): Promise<MapData | null> {
  const key = `${base}#${built ?? ''}`
  let map = loading.get(key)
  if (!map) {
    map = fetch(`${base}/map.json`, { cache: 'no-store', signal: AbortSignal.timeout(10_000) })
      .then((response) => (response.ok ? response.json() : null))
      .then(async (manifest) => {
        if (!validManifest(manifest)) return null
        // The export's own folder (each export writes a new one), or `tiles` from before it named one.
        const folder = `${base}/${manifest.tiles ?? 'tiles'}`
        // Its tiles of open sea alone, listed and not written (seaTiles.ts): known before the map asks for any.
        // If that list cannot be read, the map still draws from its plain tiles (missing sea tiles
        // read as empty); losing the whole map over the sea list would be worse.
        let sea = false
        if (manifest.seaTiles) {
          try {
            await loadSeaTiles(folder, `${base}/${manifest.seaTiles}`)
            sea = true
          } catch {
            sea = false
          }
        }
        return { manifest, folder, sea }
      })
      .then((read) => {
        if (!read) return null
        const { manifest, folder, sea } = read
        return {
          tiles: sea ? seaTilesUrl(folder) : `${folder}/{z}/{x}/{y}.pbf`,
          surfaces: manifest.surfaces ? `${base}/${manifest.surfaces}/{z}/{x}/{y}.pbf` : null,
          raised: manifest.surfaces ? `${base}/${manifest.surfaces}/raised` : null,
          meshes: manifest.meshes ? `${base}/${manifest.meshes}` : null,
          signs: manifest.signs ? `${base}/${manifest.tiles}/${manifest.signs}` : null,
          minzoom: manifest.minzoom,
          maxzoom: manifest.maxzoom,
          bounds: manifest.bounds,
          world: manifest.world?.file
            ? {
                url: `${base}/${manifest.world.file}`,
                bounds: manifest.world.bounds,
                cut: manifest.world.cut ?? [null, null, null, null],
              }
            : null,
          centre: manifest.centre,
          labels: (manifest.labels ?? []).filter(
            (label: MapLabel) =>
              label && typeof label.name === 'string' && typeof label.kind === 'string' && finitePair(label.at),
          ),
          places: manifest.places ? `${base}/${manifest.places}` : null,
          countries: manifest.countries ? `${base}/${manifest.countries}` : null,
          scale: manifest.scale ?? ETS2_SCALE,
        }
      })
      .catch(() => null)
    // A failed load is not cached for ever: the next mount or host word retries (the map may have
    // finished building, or the host's file service may have recovered).
    void map.then((data) => {
      if (data === null && loading.get(key) === map) loading.delete(key)
    })
    loading.set(key, map)
  }
  return map
}

/** The map shown now: `null` if there is none, `undefined` until it's known. */
export function loadMapData(): Promise<MapData | null | undefined> {
  const { base, built } = useMapFolder.getState()
  return base === null || base === undefined ? Promise.resolve(base) : load(base, built)
}

/** Calls `listener` whenever the map shown changes (another map, another build of it, or the host first
 * saying which). Returns the function that stops it. */
export function onMapChange(listener: () => void): () => void {
  return useMapFolder.subscribe(listener)
}

// Fetched as soon as the page knows the map, so it's ready by the time a screen shows it.
useMapFolder.subscribe((state) => {
  if (state.base) load(state.base, state.built)
})
void loadMapData()

/** The map, `null` if there is none, `undefined` while it loads (or until the host says which). Another
 * map (another profile played) comes as it loads. */
export function useMapData(): MapData | null | undefined {
  const base = useMapFolder((state) => state.base)
  const built = useMapFolder((state) => state.built)
  const key = `${base}#${built ?? ''}`
  const [loaded, setLoaded] = useState<{ key: string; data: MapData | null } | null>(null)
  // Bumped when the host names the map again after a failed load, so the retry the cache allows
  // actually reaches this hook instead of leaving it showing no map until a remount.
  const [attempt, setAttempt] = useState(0)
  useEffect(
    () =>
      onMapChange(() => {
        if (loaded?.key === key && loaded.data === null) setAttempt((count) => count + 1)
      }),
    [loaded, key],
  )
  useEffect(() => {
    if (!base) return
    let current = true
    load(base, built).then((data) => current && setLoaded({ key, data }))
    return () => {
      current = false
    }
  }, [base, built, key, attempt])
  if (base === null || base === undefined) return base
  return loaded?.key === key ? loaded.data : undefined
}

/** The map shown's scale between cities ([`MapData.scale`]; ETS2's while none is shown yet), for distances and times
 * in the units the game's GPS gives (shared/format.ts). */
export function useMapScale(): number {
  return useMapData()?.scale ?? ETS2_SCALE
}
