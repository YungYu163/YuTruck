import type maplibregl from 'maplibre-gl'
import type { CustomLayerInterface, CustomRenderMethodInput } from 'maplibre-gl'
import type { Appearance } from '../state/appearance'
import { RAISED_LAYER } from './raisedRoads'
import {
  BUILDING_LIGHT_SPHERE,
  BUILDING_LIGHT_STRENGTH,
  BUILDING_RISE_ZOOMS,
  ROUTE_LOWEST_LAYER,
  buildingColour,
  flatBuildingColour,
} from './style'

/**
 * 建築按真實形狀上圖：遊戲本身的三角面來自地圖檔案（crates/mapdata 的 meshes.rs）。
 * 每個模型自成一檔、只讀一次，再按圖磚檔案的擺放位置重複繪製；橋身的三角面則隨
 * 其圖磚檔案一併到來，畫法與橋面道路相同。近處用一米格網合併的細三角面（地標
 * 保持原樣），遠處改用四米格網。光照跟 MapLibre 畫隆起輪廓時一致（style.ts 的
 * BUILDING_LIGHT）；那些輪廓仍負責離地之物（例如加油站頂棚，貨車駛入其下時
 * 不畫）與結構組的大廳。
 *
 * 關閉 3D 建築時（companion 的地圖頁），同一批形狀改為平貼地圖：用平面建築
 * 本身的顏色、不打光，回到有 3D 建築之前的地圖模樣；橋身模型此時不畫，
 * 反正其道路照樣繪製。
 */

export const MESH_LAYER = 'building-shapes'

/* ---- 檔案格式 ---- */

/** 圖磚檔案所在的縮放級別，以及該級別橫向的圖磚總數。 */
const TILE_FILE_ZOOM = 14
const TILE_GRID_SPAN = 2 ** TILE_FILE_ZOOM
/** 檔案內的點可以超出所屬圖磚多遠，以圖磚寬度為單位（meshes.rs）。 */
const OVERSHOOT_SHARE = 0.5
const MODEL_FILE_MARK = 0x314d5057
const TILE_FILE_MARK = 0x31545057
/** 一筆擺放紀錄佔多少位元組。 */
const PLACING_STRIDE = 28
/** 擺放紀錄中「上方無道路壓住」的標記值。 */
const UNCAPPED_MARK = 65535

/* ---- 載入與快取上限 ---- */

/** 超出畫面多遠的圖磚不載入（圖磚寬度）；最多保留多少塊、同時載入多少塊。 */
const VIEW_MARGIN_TILES = 0.5
const TILE_CACHE_LIMIT = 48
const TILE_FETCH_LIMIT = 6
const MODEL_CACHE_LIMIT = 1500
/** 同時抓取的模型檔案數：一個到手便開始下一個，近者先行。 */
const MODEL_FETCH_LIMIT = 16
/** 每隔多久重新查看畫面周邊要載入甚麼（毫秒）。 */
const RESCAN_INTERVAL_MS = 300

/* ---- 細節與光影 ---- */

/** 近處（用模型較細三角面）的門檻：縮放級別，以及離畫面中心多少塊圖磚以內。 */
const FINE_DETAIL_ZOOM = 16
const FINE_DETAIL_RADIUS = 1
/** 一米在 MapLibre 世界座標（x、y 皆 0 至 1）中佔多少。 */
const METRE_IN_WORLD = 1 / 40075016.686
/** 牆面最暗可以比其頂面暗多少（MapLibre 在 BUILDING_LIGHT 強度下的垂直漸變）。 */
const WALL_FOOT_SHADE = 0.7 + (0.98 - 0.7) * (1 - BUILDING_LIGHT_STRENGTH)

/* ---- 著色器 ---- */

const BUILDING_VERTEX_GLSL = `#version 300 es
uniform mat4 u_matrix;
uniform float u_rise;
uniform float u_unit;
uniform float u_top;
uniform float u_bridge;
in vec3 a_pos;
in vec2 a_at;
in float a_yaw;
in vec3 a_scale;
in float a_cap;
out vec3 v_worldPos;
out float v_wallShade;
const float OVERSHOOT = ${OVERSHOOT_SHARE};
const float METRE_WORLD = ${METRE_IN_WORLD};
const float TILE_SPAN = ${TILE_GRID_SPAN}.0;
void main() {
  vec2 tilePos;
  float heightM;
  float topM;
  if (u_bridge > 0.5) {
    tilePos = a_pos.xy / 65535.0 * (1.0 + 2.0 * OVERSHOOT) - OVERSHOOT;
    heightM = a_pos.z * 0.01;
    topM = heightM;
  } else {
    // 先縮放，再繞垂直軸轉向，與遊戲轉動其節點的方式相同（buildings.rs 的 place）。
    vec3 scaled = a_pos * u_unit * vec3(a_scale.x, abs(a_scale.y), a_scale.z);
    float cosYaw = cos(a_yaw);
    float sinYaw = sin(a_yaw);
    vec2 groundOffset = vec2(scaled.x * cosYaw + scaled.z * sinYaw, -scaled.x * sinYaw + scaled.z * cosYaw);
    tilePos = a_at * (1.0 + 2.0 * OVERSHOOT) - OVERSHOOT + groundOffset * METRE_WORLD * TILE_SPAN;
    // 上方有道路壓住時，停在道路之下（raised.rs 的 Decks::over）。
    heightM = a_cap < ${UNCAPPED_MARK}.0 ? min(scaled.y, a_cap * 0.01) : scaled.y;
    topM = u_top * abs(a_scale.y);
  }
  heightM *= u_rise;
  // MapLibre 的垂直漸變：牆面越近牆腳越暗，程度視乎建築有多高。
  v_wallShade = clamp(heightM / max(topM * u_rise, 0.01) * pow(max(topM, 0.0) / 150.0, 0.5), ${WALL_FOOT_SHADE}, 1.0);
  v_worldPos = vec3(tilePos / (METRE_WORLD * TILE_SPAN), heightM);
  gl_Position = u_matrix * vec4(tilePos, heightM * METRE_WORLD, 1.0);
}`

const BUILDING_FRAGMENT_GLSL = `#version 300 es
precision highp float;
uniform vec3 u_colour;
uniform vec3 u_light;
uniform float u_flat;
in vec3 v_worldPos;
in float v_wallShade;
out vec4 fragColour;
const float LIGHT_STRENGTH = ${BUILDING_LIGHT_STRENGTH};
void main() {
  // 平面模式（3D 建築關閉）：只留形狀與其顏色。
  if (u_flat > 0.5) {
    fragColour = vec4(u_colour, 1.0);
    return;
  }
  // 面本身的朝向（x 向東、y 向南、z 向上），與地圖輪廓取法相同：按 MapLibre 的方式打光。
  vec3 faceNormal = -normalize(cross(dFdx(v_worldPos), dFdy(v_worldPos)));
  float luminance = dot(u_colour, vec3(0.2126, 0.7152, 0.0722));
  float lightFactor = clamp(dot(faceNormal, u_light), 0.0, 1.0);
  lightFactor = mix(1.0 - LIGHT_STRENGTH, max(1.0 - luminance + LIGHT_STRENGTH, 1.0), lightFactor);
  if (abs(faceNormal.z) < 0.5) lightFactor *= v_wallShade;
  fragColour = vec4(clamp((u_colour + 0.03) * lightFactor, 0.0, 1.0), 1.0);
}`

/* ---- 資料型別 ---- */

type TileKey = `${number}/${number}`

/** 一塊圖磚中，連續擺放同一模型的一段。 */
interface ModelRun {
  model: number
  first: number
  count: number
}

interface LoadedTile {
  x: number
  y: number
  placings: ArrayBuffer
  runs: ModelRun[]
  bridge: Uint16Array
  placingBuffer: WebGLBuffer | null
  bridgeVao: WebGLVertexArrayObject | null
  bridgeBuffer: WebGLBuffer | null
}

interface DetailLevel {
  vertices: Int16Array
  indices: Uint16Array | Uint32Array
  vao: WebGLVertexArrayObject | null
  vertexBuffer: WebGLBuffer | null
  indexBuffer: WebGLBuffer | null
}

interface BuildingModel {
  unit: number
  top: number
  levels: DetailLevel[]
  used: number
}

export interface BuildingMeshes {
  /** 保持畫面周邊的圖磚與其模型已載入。每幀呼叫，內部隔一段時間才真正查看。 */
  update(now: number): void
  setShown(shown: boolean): void
  /** 目前手上有甚麼：供排查之用。 */
  stats(): {
    known: number
    tiles: number
    loading: number
    models: number
    loadingModels: number
    unreadable: number
    drawn: number
  }
}

/* ---- 共用小工具 ---- */

/** 把 `main` 改寫成以圖磚寬度為單位、原點在 (x, y) 的矩陣（x、y 亦以圖磚寬度計，如 raisedRoads.ts）。 */
function tileLocalMatrix(main: ArrayLike<number>, x: number, y: number): Float32Array {
  const local = new Float32Array(16)
  for (let column = 0; column < 4; column++) {
    local[column] = main[column] / TILE_GRID_SPAN
    local[4 + column] = main[4 + column] / TILE_GRID_SPAN
    local[8 + column] = main[8 + column]
    local[12 + column] = (main[column] * x + main[4 + column] * y) / TILE_GRID_SPAN + main[12 + column]
  }
  return local
}

/** 編譯並連結一對著色器，回傳程式。 */
function linkProgram(gl: WebGL2RenderingContext, vertexGlsl: string, fragmentGlsl: string): WebGLProgram {
  const shaderProgram = gl.createProgram()
  const stages = [
    [gl.VERTEX_SHADER, vertexGlsl],
    [gl.FRAGMENT_SHADER, fragmentGlsl],
  ] as const
  for (const [stageKind, glslText] of stages) {
    const shader = gl.createShader(stageKind)!
    gl.shaderSource(shader, glslText)
    gl.compileShader(shader)
    gl.attachShader(shaderProgram, shader)
  }
  gl.linkProgram(shaderProgram)
  return shaderProgram
}

/** 有時限的抓取，避免檔案服務無回應時一直等。 */
function fetchWithTimeout(url: string): Promise<Response> {
  return fetch(url, { signal: AbortSignal.timeout(15_000) })
}

/** 把回應的 gzip 內容解開；回應不妥時回傳 `null`。 */
async function inflateGzip(response: Response): Promise<ArrayBuffer | null> {
  if (!response.ok || !response.body) return null
  return new Response(response.body.pipeThrough(new DecompressionStream('gzip'))).arrayBuffer()
}

/** 向上對齊至 4 位元組邊界（模型檔案各段的排法）。 */
function alignToFour(byteCount: number): number {
  return (byteCount + 3) & ~3
}

/** 經度換算成圖磚橫座標（以圖磚寬度計）。 */
function longitudeToTileX(longitude: number): number {
  return ((longitude + 180) / 360) * TILE_GRID_SPAN
}

/** 緯度換算成圖磚縱座標（以圖磚寬度計，墨卡托投影）。 */
function latitudeToTileY(latitude: number): number {
  return (0.5 - Math.log(Math.tan(Math.PI / 4 + (latitude * Math.PI) / 360)) / (2 * Math.PI)) * TILE_GRID_SPAN
}

/** 角度換弧度。 */
function degreesToRadians(degrees: number): number {
  return (degrees * Math.PI) / 180
}

/** 建築升起的比例：縮放落在升起區間內時由 0 漸進至 1，區間外夾住。 */
function riseShare(zoom: number): number {
  return Math.min(Math.max((zoom - BUILDING_RISE_ZOOMS[0]) / (BUILDING_RISE_ZOOMS[1] - BUILDING_RISE_ZOOMS[0]), 0), 1)
}

/** 釋放一個緩衝區（若已建立）。 */
function releaseBuffer(gl: WebGL2RenderingContext, buffer: WebGLBuffer | null) {
  if (buffer) gl.deleteBuffer(buffer)
}

/** 釋放一個頂點陣列物件（若已建立）。 */
function releaseVao(gl: WebGL2RenderingContext, vao: WebGLVertexArrayObject | null) {
  if (vao) gl.deleteVertexArray(vao)
}

/* ---- 讀檔 ---- */

/** 讀一個模型檔案（meshes.rs）；檔案不完整時回傳 `null`。 */
export function readModel(bytes: ArrayBuffer): BuildingModel | null {
  const view = new DataView(bytes)
  if (bytes.byteLength < 16 || view.getUint32(0, true) !== MODEL_FILE_MARK) return null
  const [unit, top, levelCount] = [view.getFloat32(4, true), view.getFloat32(8, true), view.getUint32(12, true)]
  // 先把每一層的檔頭（頂點數、索引數、索引位元組寬）全部讀出，再逐層核對長度。
  const levelHeads: number[][] = []
  for (let levelIndex = 0; levelIndex < levelCount; levelIndex++) {
    const head: number[] = []
    for (let field = 0; field < 3; field++) head.push(view.getUint32(16 + levelIndex * 12 + field * 4, true))
    levelHeads.push(head)
  }
  let cursor = 16 + levelCount * 12
  const levels: DetailLevel[] = []
  for (const [vertexCount, indexCount, indexBytes] of levelHeads) {
    const verticesEnd = cursor + alignToFour(vertexCount * 6)
    const indicesEnd = verticesEnd + alignToFour(indexCount * indexBytes)
    if (indicesEnd > bytes.byteLength || (indexBytes !== 2 && indexBytes !== 4)) return null
    const vertices = new Int16Array(bytes, cursor, vertexCount * 3)
    const indices =
      indexBytes === 2
        ? new Uint16Array(bytes, verticesEnd, indexCount)
        : new Uint32Array(bytes, verticesEnd, indexCount)
    levels.push({ vertices, indices, vao: null, vertexBuffer: null, indexBuffer: null })
    cursor = indicesEnd
  }
  return { unit, top, levels, used: 0 }
}

/** 把一塊圖磚的擺放紀錄按模型分段：相鄰同模型併成一段。 */
function groupPlacings(view: DataView, placingCount: number): ModelRun[] {
  const runs: ModelRun[] = []
  for (let index = 0; index < placingCount; index++) {
    const modelId = view.getUint32(12 + index * PLACING_STRIDE, true)
    const previous = runs.at(-1)
    if (previous && previous.model === modelId) previous.count++
    else runs.push({ model: modelId, first: index, count: 1 })
  }
  return runs
}

/** 讀一塊圖磚的檔案（meshes.rs）；檔案不完整時回傳 `null`。 */
export function readTile(x: number, y: number, bytes: ArrayBuffer): LoadedTile | null {
  const view = new DataView(bytes)
  if (bytes.byteLength < 12 || view.getUint32(0, true) !== TILE_FILE_MARK) return null
  const [placingCount, bridgeVertexCount] = [view.getUint32(4, true), view.getUint32(8, true)]
  const bridgeStart = 12 + placingCount * PLACING_STRIDE
  if (bridgeStart + bridgeVertexCount * 6 > bytes.byteLength) return null
  const runs = groupPlacings(view, placingCount)
  return {
    x,
    y,
    placings: bytes.slice(12, bridgeStart),
    runs,
    bridge: new Uint16Array(bytes.slice(bridgeStart, bridgeStart + bridgeVertexCount * 6)),
    placingBuffer: null,
    bridgeVao: null,
    bridgeBuffer: null,
  }
}

/** 光線朝向地圖的方向（x 向東、y 向南、z 向上），按 MapLibre 在 `bearing` 度方位時的取法（fill-extrusion）。 */
export function lightAt(bearing: number): [number, number, number] {
  const [radius, azimuth, polar] = BUILDING_LIGHT_SPHERE
  const azimuthRadians = degreesToRadians(azimuth + 90)
  const polarRadians = degreesToRadians(polar)
  const [x, y, z] = [
    radius * Math.cos(azimuthRadians) * Math.sin(polarRadians),
    radius * Math.sin(azimuthRadians) * Math.sin(polarRadians),
    radius * Math.cos(polarRadians),
  ]
  const turnRadians = degreesToRadians(bearing)
  const [cosTurn, sinTurn] = [Math.cos(turnRadians), Math.sin(turnRadians)]
  return [cosTurn * x - sinTurn * y, sinTurn * x + cosTurn * y, z]
}

/* ---- 圖層本體 ---- */

/** 地址 `address` 處地圖檔案的真實形狀建築，以 `appearance()` 的外觀上色。 */
export function buildingMeshes(map: maplibregl.Map, address: string, appearance: () => Appearance): BuildingMeshes {
  const loadedTiles = new Map<TileKey, LoadedTile>()
  const tilesInFlight = new Set<TileKey>()
  const loadedModels = new Map<number, BuildingModel>()
  const modelsInFlight = new Set<number>()
  const brokenModels = new Set<number>()
  /** 想要但尚未到手的模型，近者排前。 */
  let modelQueue: number[] = []
  let knownTiles: Set<TileKey> | null = null
  let lastScanAt = -Infinity
  let glContext: WebGL2RenderingContext | null = null
  let shaderProgram: WebGLProgram | null = null
  let uniformSlots: Record<string, WebGLUniformLocation | null> = {}
  const attributeSlots: Record<string, number> = {}
  let raisedMode = true
  let frameCounter = 0
  /** 太密的查看請求先記下，稍後補一次：屆時地圖可能已靜止、不再自行重畫。 */
  let rescanTimer: ReturnType<typeof setTimeout> | null = null
  let drawnLastFrame = 0

  /* -- 索引與抓取 -- */

  const fetchTileIndex = (attempt: number) => {
    void fetchWithTimeout(`${address}/index.json`)
      .then((response) => {
        if (!response.ok) throw new Error(String(response.status))
        return response.json() as Promise<[number, number][]>
      })
      .then((tileList) => {
        knownTiles = new Set(tileList.map(([tileX, tileY]) => `${tileX}/${tileY}` as TileKey))
        lastScanAt = -Infinity
      })
      .catch(() => {
        // 一時失敗（地圖仍在建立、檔案服務未就緒）便重試，不要令整層建築
        // 要等重新載入頁面才回來。
        if (attempt < 3) setTimeout(() => fetchTileIndex(attempt + 1), 5000 * (attempt + 1))
        else knownTiles = new Set()
      })
  }
  fetchTileIndex(0)

  function fetchTile(key: TileKey, x: number, y: number) {
    tilesInFlight.add(key)
    void fetchWithTimeout(`${address}/${x}/${y}.bin`)
      .then(inflateGzip)
      .then((bytes) => {
        const tile = bytes && readTile(x, y, bytes)
        if (!tile) {
          knownTiles?.delete(key)
          return
        }
        loadedTiles.set(key, tile)
        map.triggerRepaint()
      })
      .catch(() => knownTiles?.delete(key))
      .finally(() => tilesInFlight.delete(key))
  }

  function fetchModel(modelId: number) {
    modelsInFlight.add(modelId)
    void fetchWithTimeout(`${address}/models/${modelId}.bin`)
      .then(inflateGzip)
      .then((bytes) => {
        const model = bytes && readModel(bytes)
        if (!model) {
          brokenModels.add(modelId)
          return
        }
        loadedModels.set(modelId, model)
        map.triggerRepaint()
      })
      .catch(() => brokenModels.add(modelId))
      .finally(() => {
        modelsInFlight.delete(modelId)
        drainModelQueue()
      })
  }

  /** 在同時抓取上限之內，把排隊的模型逐個開始抓取。 */
  function drainModelQueue() {
    while (modelsInFlight.size < MODEL_FETCH_LIMIT && modelQueue.length > 0) {
      const modelId = modelQueue.shift()!
      if (!loadedModels.has(modelId) && !modelsInFlight.has(modelId) && !brokenModels.has(modelId)) fetchModel(modelId)
    }
  }

  /* -- 淘汰 -- */

  function evictTile(key: TileKey, tile: LoadedTile) {
    if (glContext) {
      releaseBuffer(glContext, tile.placingBuffer)
      releaseBuffer(glContext, tile.bridgeBuffer)
      releaseVao(glContext, tile.bridgeVao)
    }
    loadedTiles.delete(key)
  }

  function evictModel(modelId: number, model: BuildingModel) {
    if (glContext) {
      for (const level of model.levels) {
        releaseBuffer(glContext, level.vertexBuffer)
        releaseBuffer(glContext, level.indexBuffer)
        releaseVao(glContext, level.vao)
      }
    }
    loadedModels.delete(modelId)
  }

  /* -- 畫面範圍 -- */

  /** 畫面涵蓋的圖磚範圍再外加一點：x0、y0、x1、y1，以圖磚寬度計。 */
  function visibleTileBox(): [number, number, number, number] {
    const bounds = map.getBounds()
    return [
      longitudeToTileX(bounds.getWest()) - VIEW_MARGIN_TILES,
      latitudeToTileY(bounds.getNorth()) - VIEW_MARGIN_TILES,
      longitudeToTileX(bounds.getEast()) + VIEW_MARGIN_TILES,
      latitudeToTileY(bounds.getSouth()) + VIEW_MARGIN_TILES,
    ]
  }

  /** 畫面中心所在的圖磚座標。 */
  function viewCentreTile(): [number, number] {
    const { lng, lat } = map.getCenter()
    return [longitudeToTileX(lng), latitudeToTileY(lat)]
  }

  /* -- 定期查看：補載入、淘汰、排模型 -- */

  function scanAroundView(now: number) {
    if (!knownTiles || map.getZoom() < BUILDING_RISE_ZOOMS[0]) return
    if (now - lastScanAt < RESCAN_INTERVAL_MS) {
      rescanTimer ??= setTimeout(() => {
        rescanTimer = null
        map.triggerRepaint()
      }, RESCAN_INTERVAL_MS)
      return
    }
    lastScanAt = now
    const [x0, y0, x1, y1] = visibleTileBox()
    const [centreX, centreY] = viewCentreTile()
    const distanceSquared = (tileX: number, tileY: number) =>
      (tileX + 0.5 - centreX) ** 2 + (tileY + 0.5 - centreY) ** 2
    const insideView = (tileX: number, tileY: number) =>
      tileX + 1 >= x0 && tileX <= x1 && tileY + 1 >= y0 && tileY <= y1

    // 畫面內已知存在、但未載入亦未在途的圖磚。
    const missingTiles: [number, TileKey, number, number][] = []
    for (let tileX = Math.floor(x0); tileX <= x1; tileX++) {
      for (let tileY = Math.floor(y0); tileY <= y1; tileY++) {
        const key: TileKey = `${tileX}/${tileY}`
        if (knownTiles.has(key) && !loadedTiles.has(key) && !tilesInFlight.has(key))
          missingTiles.push([distanceSquared(tileX, tileY), key, tileX, tileY])
      }
    }
    // 近者先載入，且不超過保留上限。
    missingTiles.sort((nearer, further) => nearer[0] - further[0])
    const cacheRoom = Math.max(TILE_CACHE_LIMIT - loadedTiles.size, 0)
    const fetchBudget = Math.min(Math.max(TILE_FETCH_LIMIT - tilesInFlight.size, 0), cacheRoom + 1)
    for (const [, key, tileX, tileY] of missingTiles.slice(0, fetchBudget)) {
      fetchTile(key, tileX, tileY)
    }
    if (loadedTiles.size > TILE_CACHE_LIMIT || missingTiles.length > 0) {
      for (const [key, tile] of loadedTiles) {
        if (!insideView(tile.x, tile.y)) evictTile(key, tile)
      }
    }

    // 畫面內圖磚所擺放的模型，近處圖磚的先排。
    const wantedModels: number[] = []
    const tilesInView = [...loadedTiles.values()].filter((tile) => insideView(tile.x, tile.y))
    tilesInView.sort((nearer, further) => distanceSquared(nearer.x, nearer.y) - distanceSquared(further.x, further.y))
    for (const tile of tilesInView) {
      for (const run of tile.runs) {
        if (!loadedModels.has(run.model) && !modelsInFlight.has(run.model) && !brokenModels.has(run.model))
          wantedModels.push(run.model)
      }
    }
    modelQueue = [...new Set(wantedModels)]
    drainModelQueue()
    if (loadedModels.size > MODEL_CACHE_LIMIT) {
      const modelsByLastUse = [...loadedModels].sort((older, newer) => older[1].used - newer[1].used)
      for (const [modelId, model] of modelsByLastUse.slice(0, loadedModels.size - MODEL_CACHE_LIMIT))
        evictModel(modelId, model)
    }
  }

  /* -- 上載至 GPU -- */

  function uploadDetailLevel(gl: WebGL2RenderingContext, level: DetailLevel) {
    level.vao = gl.createVertexArray()
    level.vertexBuffer = gl.createBuffer()
    level.indexBuffer = gl.createBuffer()
    gl.bindVertexArray(level.vao)
    gl.bindBuffer(gl.ARRAY_BUFFER, level.vertexBuffer)
    gl.bufferData(gl.ARRAY_BUFFER, level.vertices, gl.STATIC_DRAW)
    gl.enableVertexAttribArray(attributeSlots.a_pos)
    gl.vertexAttribPointer(attributeSlots.a_pos, 3, gl.SHORT, false, 6, 0)
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, level.indexBuffer)
    gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, level.indices, gl.STATIC_DRAW)
    // 擺放屬性：每筆擺放推進一格（instanced），指標在繪製時按段設定。
    for (const attributeName of ['a_at', 'a_yaw', 'a_scale', 'a_cap']) {
      gl.enableVertexAttribArray(attributeSlots[attributeName])
      gl.vertexAttribDivisor(attributeSlots[attributeName], 1)
    }
    gl.bindVertexArray(null)
  }

  function uploadTileBuffers(gl: WebGL2RenderingContext, tile: LoadedTile) {
    tile.placingBuffer = gl.createBuffer()
    gl.bindBuffer(gl.ARRAY_BUFFER, tile.placingBuffer)
    gl.bufferData(gl.ARRAY_BUFFER, tile.placings, gl.STATIC_DRAW)
    if (tile.bridge.length > 0) {
      tile.bridgeVao = gl.createVertexArray()
      tile.bridgeBuffer = gl.createBuffer()
      gl.bindVertexArray(tile.bridgeVao)
      gl.bindBuffer(gl.ARRAY_BUFFER, tile.bridgeBuffer)
      gl.bufferData(gl.ARRAY_BUFFER, tile.bridge, gl.STATIC_DRAW)
      gl.enableVertexAttribArray(attributeSlots.a_pos)
      gl.vertexAttribPointer(attributeSlots.a_pos, 3, gl.UNSIGNED_SHORT, false, 6, 0)
      gl.bindVertexArray(null)
    }
  }

  /** 把一段擺放的屬性指標指到圖磚擺放緩衝區的對應位置。 */
  function bindPlacingAttributes(gl: WebGL2RenderingContext, tile: LoadedTile, run: ModelRun) {
    gl.bindBuffer(gl.ARRAY_BUFFER, tile.placingBuffer)
    const runOffset = run.first * PLACING_STRIDE
    gl.vertexAttribPointer(attributeSlots.a_at, 2, gl.UNSIGNED_SHORT, true, PLACING_STRIDE, runOffset + 4)
    gl.vertexAttribPointer(attributeSlots.a_yaw, 1, gl.FLOAT, false, PLACING_STRIDE, runOffset + 8)
    gl.vertexAttribPointer(attributeSlots.a_scale, 3, gl.FLOAT, false, PLACING_STRIDE, runOffset + 12)
    gl.vertexAttribPointer(attributeSlots.a_cap, 1, gl.UNSIGNED_SHORT, false, PLACING_STRIDE, runOffset + 24)
  }

  /** 新的 GL 環境之下，舊環境建立的物件全部作廢，先逐一清掉紀錄。 */
  function forgetGlObjects() {
    for (const tile of loadedTiles.values())
      Object.assign(tile, { placingBuffer: null, bridgeVao: null, bridgeBuffer: null })
    for (const model of loadedModels.values()) {
      for (const level of model.levels) Object.assign(level, { vao: null, vertexBuffer: null, indexBuffer: null })
    }
  }

  /* -- 自訂圖層 -- */

  const customLayer: CustomLayerInterface = {
    id: MESH_LAYER,
    type: 'custom',
    renderingMode: '3d',
    onAdd(_, rawContext) {
      const gl = rawContext as WebGL2RenderingContext
      glContext = gl
      forgetGlObjects()
      shaderProgram = linkProgram(gl, BUILDING_VERTEX_GLSL, BUILDING_FRAGMENT_GLSL)
      uniformSlots = Object.fromEntries(
        ['u_matrix', 'u_rise', 'u_unit', 'u_top', 'u_bridge', 'u_colour', 'u_light', 'u_flat'].map((uniformName) => [
          uniformName,
          gl.getUniformLocation(shaderProgram!, uniformName),
        ]),
      )
      for (const attributeName of ['a_pos', 'a_at', 'a_yaw', 'a_scale', 'a_cap'])
        attributeSlots[attributeName] = gl.getAttribLocation(shaderProgram, attributeName)
    },
    render(rawContext, args: CustomRenderMethodInput) {
      const gl = rawContext as WebGL2RenderingContext
      const zoom = map.getZoom()
      if (zoom < BUILDING_RISE_ZOOMS[0] || !shaderProgram || loadedTiles.size === 0) return
      frameCounter++
      // 3D 建築關閉：平貼。
      const flatMode = !raisedMode
      const rise = flatMode ? 0 : riseShare(zoom)
      const mainMatrix = args.defaultProjectionData.mainMatrix
      const [x0, y0, x1, y1] = visibleTileBox()
      const [centreX, centreY] = viewCentreTile()
      gl.useProgram(shaderProgram)
      gl.uniform1f(uniformSlots.u_rise, rise)
      gl.uniform3fv(uniformSlots.u_colour, flatMode ? flatBuildingColour(appearance()) : buildingColour(appearance()))
      gl.uniform3fv(uniformSlots.u_light, lightAt(map.getBearing()))
      gl.uniform1f(uniformSlots.u_flat, flatMode ? 1 : 0)
      gl.disable(gl.CULL_FACE)
      gl.disable(gl.STENCIL_TEST)
      gl.disable(gl.BLEND)
      gl.enable(gl.DEPTH_TEST)
      gl.depthFunc(gl.LEQUAL)
      gl.depthMask(true)
      drawnLastFrame = 0
      for (const tile of loadedTiles.values()) {
        if (tile.x + 1 < x0 || tile.x > x1 || tile.y + 1 < y0 || tile.y > y1) continue
        if (!tile.placingBuffer) uploadTileBuffers(gl, tile)
        gl.uniformMatrix4fv(uniformSlots.u_matrix, false, tileLocalMatrix(mainMatrix, tile.x, tile.y))
        const fineDetail =
          zoom >= FINE_DETAIL_ZOOM &&
          Math.hypot(tile.x + 0.5 - centreX, tile.y + 0.5 - centreY) <= FINE_DETAIL_RADIUS + 0.75
        gl.uniform1f(uniformSlots.u_bridge, 0)
        for (const run of tile.runs) {
          const model = loadedModels.get(run.model)
          if (!model) continue
          model.used = frameCounter
          const level = model.levels[fineDetail ? 0 : Math.min(1, model.levels.length - 1)]
          if (!level || level.indices.length === 0) continue
          if (!level.vao) uploadDetailLevel(gl, level)
          gl.bindVertexArray(level.vao)
          bindPlacingAttributes(gl, tile, run)
          gl.uniform1f(uniformSlots.u_unit, model.unit)
          gl.uniform1f(uniformSlots.u_top, model.top)
          const indexType = level.indices instanceof Uint32Array ? gl.UNSIGNED_INT : gl.UNSIGNED_SHORT
          gl.drawElementsInstanced(gl.TRIANGLES, level.indices.length, indexType, 0, run.count)
          drawnLastFrame += run.count
        }
        if (tile.bridgeVao && !flatMode) {
          gl.bindVertexArray(tile.bridgeVao)
          gl.uniform1f(uniformSlots.u_bridge, 1)
          gl.drawArrays(gl.TRIANGLES, 0, tile.bridge.length / 3)
        }
      }
      gl.bindVertexArray(null)
    },
  }

  /** 隆起（3D 建築開啟）或平貼。 */
  function applyShown(shown: boolean) {
    if (shown === raisedMode) return
    raisedMode = shown
    lastScanAt = -Infinity
    map.triggerRepaint()
  }

  // 環境遺失後要重新掛上：MapLibre 還原樣式時不會帶回這類圖層。位置在隆起道路之下，
  // 因為隆起道路要讀它留在深度緩衝區的內容。
  map.on('style.load', () => {
    map.addLayer(customLayer, map.getLayer(RAISED_LAYER) ? RAISED_LAYER : ROUTE_LOWEST_LAYER)
  })

  const collectStats = () => ({
    known: knownTiles?.size ?? -1,
    tiles: loadedTiles.size,
    loading: tilesInFlight.size,
    models: loadedModels.size,
    loadingModels: modelsInFlight.size,
    unreadable: brokenModels.size,
    drawn: drawnLastFrame,
  })

  return { update: scanAroundView, setShown: applyShown, stats: collectStats }
}
