import { validateStyleMin } from '@maplibre/maplibre-gl-style-spec'
import { describe, expect, it } from 'vitest'
import { cameraBounds, type MapData } from './mapData'
import { mapStyle } from './style'

const data: MapData = {
  tiles: 'http://localhost/map/tiles-1/{z}/{x}/{y}.pbf',
  surfaces: 'http://localhost/map/tiles-1/surface/{z}/{x}/{y}.pbf',
  raised: 'http://localhost/map/tiles-1/surface/raised',
  meshes: null,
  signs: 'http://localhost/map/signs',
  minzoom: 6,
  maxzoom: 14,
  bounds: [-1, -1, 1, 1],
  world: null,
  centre: [0, 0],
  labels: [],
  places: null,
  trafficLights: null,
  countries: null,
  scale: 19,
  builder: 61,
}

describe('the map style', () => {
  // A style MapLibre refuses draws no map at all: the tunnels' colour wrapped round the dark map's zoom curve
  // did (a zoom curve may only be an expression's outermost), and the cab showed none (owner 2026-10-22).
  it.each(['light', 'dark'] as const)('is one MapLibre takes, in %s', (appearance) => {
    expect(validateStyleMin(mapStyle(appearance, data)).map((error) => error.message)).toEqual([])
  })

  // ATS's: the game's picture of North America, its sea over the page's ground and the sea beyond the picture; the
  // tiles over all of it. What hasn't loaded shows as ground, not sea.
  it('draws the game world beyond the map when it has one, else the sea all round', () => {
    const world = {
      url: 'http://localhost/map/tiles-1/world.json',
      bounds: [-9, -9, 9, 9] as [number, number, number, number],
      cut: [null, -8, 8, 8] as [number | null, number | null, number | null, number | null],
    }
    const ats = { ...data, world }
    const style = mapStyle('light', ats)
    expect(validateStyleMin(style).map((error) => error.message)).toEqual([])
    const ids = style.layers.map((layer) => layer.id)
    expect(ids.slice(ids.indexOf('beyond'), ids.indexOf('beyond') + 2)).toEqual(['beyond', 'world-sea'])
    expect(ids.indexOf('world-sea')).toBeLessThan(ids.indexOf('sea'))
    const beyond = (map: MapData) => (mapStyle('light', map).sources['yestplay-beyond'] as { data: unknown }).data
    // The frame's hole: the picture's bounds, else the map's.
    expect(beyond(ats)).toMatchObject({ geometry: { coordinates: { 1: { 0: [-9, -9] } } } })
    expect(beyond(data)).toMatchObject({ geometry: { coordinates: { 1: { 0: [-1, -1] } } } })
    expect(mapStyle('light', data).layers.some((layer) => layer.id.startsWith('world'))).toBe(false)
  })

  // Lane dashes only make sense close up, over the road surfaces and under the route.
  // Motorway/trunk from zoom 15, city local/minor delayed to 15.5 so dense
  // streets stay readable; tunnel dashes are filtered out (they would show
  // through the road above the tunnel).
  it('draws lane dashes close up, above surfaces and below the route', () => {
    const style = mapStyle('light', data)
    const dash = style.layers.find((layer) => layer.id === 'lane-dash')
    expect(dash).toMatchObject({ type: 'line', 'source-layer': 'lane_dash', minzoom: 15 })
    const local = style.layers.find((layer) => layer.id === 'lane-dash-local')
    expect(local).toMatchObject({ type: 'line', 'source-layer': 'lane_dash', minzoom: 15.5 })
    for (const layer of [dash, local]) {
      expect(JSON.stringify((layer as { filter?: unknown }).filter)).toContain('tunnel')
    }
    const ids = style.layers.map((layer) => layer.id)
    expect(ids.indexOf('lane-dash')).toBeGreaterThan(ids.indexOf('surface-road'))
    expect(ids.indexOf('lane-dash-local')).toBeLessThan(ids.indexOf('route-casing'))
  })

  // Lane guidance: green usable-lane halo over the dashes, under the blue
  // route; preferred/dedicated bands deepen. Source is live GeoJSON.
  it('draws lane guidance between dashes and route', () => {
    const style = mapStyle('dark', data)
    expect(validateStyleMin(style).map((error) => error.message)).toEqual([])
    const ids = style.layers.map((layer) => layer.id)
    expect(ids.indexOf('lane-guide')).toBeGreaterThan(ids.indexOf('lane-dash-local'))
    expect(ids.indexOf('lane-guide-deep')).toBeGreaterThan(ids.indexOf('lane-guide'))
    expect(ids.indexOf('lane-guide-deep')).toBeLessThan(ids.indexOf('route-casing'))
    expect(style.sources['yestplay-lane-guide']).toMatchObject({ type: 'geojson' })
    const deep = style.layers.find((layer) => layer.id === 'lane-guide-deep')
    expect(JSON.stringify((deep as { filter?: unknown }).filter)).toContain('dedicated')
  })

  // Route-only traffic lights (Gaode-style): capsule on the route, leader
  // line and distance badge, all from the dynamic source; no far layer,
  // no whole-map capsules.
  it('draws only route traffic lights with leader and badge', () => {
    const style = mapStyle('light', data)
    const near = style.layers.find((layer) => layer.id === 'traffic-lights')
    expect(style.layers.some((layer) => layer.id === 'traffic-lights-far')).toBe(false)
    // 白色轉彎箭頭已退場（Yu 2026-12-25）：車道高亮為主引導，樣式不含箭頭圖層。
    expect(style.layers.some((layer) => layer.id.includes('turn-arrow'))).toBe(false)
    expect(near).toMatchObject({ type: 'symbol', source: 'yestplay-traffic-lights' })
    const layout = (near as { layout?: Record<string, unknown> }).layout ?? {}
    expect(layout['icon-anchor']).toBe('center')
    expect(layout['icon-allow-overlap']).toBe(true)
    expect(style.layers.find((layer) => layer.id === 'traffic-light-leaders')).toMatchObject({
      type: 'line',
      source: 'yestplay-traffic-lights',
    })
    expect(style.layers.find((layer) => layer.id === 'traffic-light-badges')).toMatchObject({
      type: 'symbol',
      source: 'yestplay-traffic-lights',
    })
    // Dynamic source starts empty: no route, no lights shown.
    const source = style.sources['yestplay-traffic-lights'] as { data: { features: unknown[] } }
    expect(source.data.features).toEqual([])
    // 沿途測速同模式：膠囊＋引線＋徽章，動態來源初始為空。
    expect(style.layers.find((layer) => layer.id === 'speed-cameras')).toMatchObject({
      type: 'symbol', source: 'yestplay-speed-cameras',
      filter: ['==', ['get', 'kind'], 'camera'],
    })
    // 渲染審視：三角牌無 minzoom 門檻、sort-key 壓地點徽章之上，
    // 跟隨縮放低於地點級別仍畫得出；圖層次序在地點徽章之後。
    const cameraLayer = style.layers.find((layer) => layer.id === 'speed-cameras') as {
      minzoom?: number; layout?: Record<string, unknown>
    }
    expect(cameraLayer.minzoom).toBeUndefined()
    expect(cameraLayer.layout?.['symbol-sort-key']).toBe(-2)
    expect(cameraLayer.layout?.['icon-allow-overlap']).toBe(true)
    const order = style.layers.map((layer) => layer.id)
    expect(order.indexOf('speed-cameras')).toBeGreaterThan(order.indexOf('places-badges'))
    expect(order.indexOf('speed-camera-badges')).toBeGreaterThan(order.indexOf('speed-cameras'))
    expect(style.layers.find((layer) => layer.id === 'speed-camera-badges')).toMatchObject({
      type: 'symbol', source: 'yestplay-speed-cameras',
    })
    const cameraSource = style.sources['yestplay-speed-cameras'] as { data: { features: unknown[] } }
    expect(cameraSource.data.features).toEqual([])
  })

  // The camera goes a degree past the map's edges, but never past where the game's picture cuts its land off.
  it('keeps the camera within the game picture where its land is cut off', () => {
    expect(cameraBounds(data)).toEqual([
      [-2, -2],
      [2, 2],
    ])
    const world = { url: 'world.json', bounds: [-9, -9, 9, 9] as [number, number, number, number] }
    const cut = { ...data, world: { ...world, cut: [null, -1.5, 1.2, 1.7] as [number | null, number | null, number | null, number | null] } }
    expect(cameraBounds(cut)).toEqual([
      [-2, -1.5],
      [1.2, 1.7],
    ])
  })
})
