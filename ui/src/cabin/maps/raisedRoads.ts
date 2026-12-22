import type maplibregl from 'maplibre-gl'
import type { CustomLayerInterface, CustomRenderMethodInput } from 'maplibre-gl'
import type { Appearance } from '../state/appearance'
import { METRES_PER_DEGREE } from './projection'
import type { RaisedLine, SurfaceAt } from './route'
import { OVER_ROUTE_LAYER, ROUTE_LOWEST_LAYER, SURFACE_SOURCE, raisedColours, routeColours, routeWidth } from './style'

/**
 * 立體道路圖層：把高架路段按真實高度畫出，令上下交疊的道路分得清層次。
 *
 * MapLibre 的線條沒有高度、擠出面每塊只有單一高度、地形每點亦只有單一高度，
 * 因此凡是「一條路從另一條路底下穿過」的場面，原生圖層都表達不到；這裏改為
 * 直接讀地圖資料管線產出的逐磚二進位檔（crates/mapdata 的 surface/raised.rs），
 * 用自家 WebGL 圖層逐磚繪製。某磚的檔案一到手，平面地圖上同一批路段的副本便
 * 透過 feature state 收起，避免重複繪製；檔案未到之前，平面
 * 副本照常顯示，道路不會憑空消失。
 *
 * 每幀的繪製次序是：先把水面補回高架路底下，再畫影子，最後由低至高逐層畫
 * 路面與側面。全程不寫入深度緩衝，之後畫的路線與交通便不會被這層切掉。
 * 另有第二個圖層壓在路線圖層之上，專畫路線中落在高架路上的段落（該些段落
 * 已由 route.ts 從平面路線中切走）。
 */

export const RAISED_LAYER = 'raised-roads'
export const RAISED_ROUTE_LAYER = 'raised-route'

// ---------------------------------------------------------------------------
// 常數
// ---------------------------------------------------------------------------

/** 路面資料由這個縮放級別起出現；高架路亦由這裏開始升起，到第二個級別升足全高。 */
const RISE_RANGE = [15, 15.5] as const
/** 二進位檔所屬的磚塊級別，以及該級別每邊的磚數。 */
const DATA_ZOOM = 14
const GRID = 2 ** DATA_ZOOM
/** 頂點可越出所屬磚塊邊界的比例（以磚寬計），與每個頂點的位元組數（格式見 raised.rs）。 */
const OVERHANG = 0.0625
const STRIDE_BYTES = 10
const STRIDE_WORDS = STRIDE_BYTES / 2
/** 高度分層數目：繪製時逐層推進，令跨磚的高路仍壓在低路之上。 */
const LEVELS = 32
const HEADER_SIZE = 8 + 4 * LEVELS
/** 離畫面中心太遠（以磚計）的磚不載入，反正也看不見。 */
const LOAD_RADIUS = 2
/** 快取保留上限與同時下載上限。 */
const KEEP_LIMIT = 40
const MAX_PARALLEL = 4
/** 掃描「還欠哪些磚」的最小間隔（毫秒），update 每幀被呼叫，不必每幀都掃。 */
const SCAN_INTERVAL_MS = 300
/** 磚內以格子索引路面三角形：每邊格數，以及一格佔多少個頂點座標單位。 */
const CELL_GRID = 64
const CELL_SPAN = 1024
/** 路線描邊寬度（像素），以及路線高出路面多少米（免被路面切掉）。 */
const ROUTE_EDGE_PX = 4
const ROUTE_LIFT_M = 0.3
/** 一米換算成 MapLibre 世界座標（x、y 皆 0 至 1）的長度；影子偏移的方向與比例（米／米）。 */
const WORLD_PER_METRE = 1 / 40075016.686
const SHADOW_SLOPE = [0.7, 0.45] as const
const SHADOW_OPACITY = 0.27
/** 路面隨高度變亮的幅度與參照高度（米）：高一截的路要看得出在上面。 */
const HEIGHT_BRIGHTEN = [0.22, 30] as const
/** 側面由全隱到全顯的高度範圍（米）：幾乎貼地的路沒有側面可看。 */
const SIDE_FADE_M = [0.5, 3] as const

/** 繪製階段編號，傳入著色器的 u_stage。 */
const PASS_WATER = 0
const PASS_SHADOW = 1
const PASS_ROAD = 2

// ---------------------------------------------------------------------------
// 著色器
// ---------------------------------------------------------------------------

const ROAD_VERTEX_GLSL = `#version 300 es
uniform mat4 u_mvp;
uniform float u_riseFrac;
uniform float u_stage;
uniform vec2 u_shadowSlope;
uniform vec3 u_palette[5];
uniform vec3 u_sideTint;
uniform vec3 u_waterTint;
uniform float u_edgePad;
uniform vec2 u_cameraDir;
in vec2 a_pos;
in float a_height;
in vec2 a_outward;
in float a_paletteIdx;
in float a_marks;
out vec3 v_tint;
out vec3 v_local;
out float v_shaded;
const float OVERHANG = ${OVERHANG};
const float WORLD_PER_METRE = ${WORLD_PER_METRE};
const float GRID = ${GRID}.0;
const vec4 OFFSCREEN = vec4(2.0, 2.0, 2.0, 1.0);
void main() {
  int marks = int(a_marks);
  bool isSide = (marks & 1) != 0;
  bool isBottom = (marks & 2) != 0;
  bool overWater = (marks & 8) != 0;
  float heightM = a_height * 0.01 * u_riseFrac;
  vec2 pos = a_pos * (1.0 + 2.0 * OVERHANG) - OVERHANG;
  v_local = vec3(pos / (WORLD_PER_METRE * GRID), heightM);
  v_tint = u_palette[int(a_paletteIdx)];
  if (isSide) v_tint = mix(v_tint, u_sideTint, smoothstep(${SIDE_FADE_M[0]}, ${SIDE_FADE_M[1]}.0, heightM));
  v_shaded = isSide ? 0.0 : 1.0;
  gl_Position = OFFSCREEN;
  if (u_stage < 0.5) {
    if (!overWater) return;
    if (isBottom) pos += a_outward * u_edgePad;
    heightM = 0.0;
    v_tint = u_waterTint;
  } else if (u_stage < 1.5) {
    if (isSide) return;
    pos += u_shadowSlope * heightM * WORLD_PER_METRE * GRID;
    heightM = 0.0;
  } else if (isSide && dot(a_outward, u_cameraDir) < 0.0) {
    // 背向鏡頭的側面其實藏在路面之後；斜坡上若照畫，每個接縫處都會露出尖角。
    return;
  }
  gl_Position = u_mvp * vec4(pos, heightM * WORLD_PER_METRE, 1.0);
}`

const ROAD_FRAGMENT_GLSL = `#version 300 es
precision highp float;
uniform float u_stage;
in vec3 v_tint;
in vec3 v_local;
in float v_shaded;
out vec4 fragColour;
void main() {
  if (u_stage < 0.5) {
    fragColour = vec4(v_tint, 1.0);
  } else if (u_stage < 1.5) {
    fragColour = vec4(0.0, 0.0, 0.0, ${SHADOW_OPACITY});
  } else {
    vec3 normal = normalize(cross(dFdx(v_local), dFdy(v_local)));
    float slopeBoost = 1.0 + min((1.0 - abs(normal.z)) * 3.0, 0.12);
    float heightBoost = 1.0 + ${HEIGHT_BRIGHTEN[0]} * smoothstep(0.0, ${HEIGHT_BRIGHTEN[1]}.0, v_local.z);
    fragColour = vec4(v_tint * mix(1.0, slopeBoost * heightBoost, v_shaded), 1.0);
  }
}`

const ROUTE_VERTEX_GLSL = `#version 300 es
uniform mat4 u_mvp;
uniform float u_riseFrac;
uniform float u_halfWidth;
in vec2 a_pos;
in float a_height;
in vec2 a_direction;
in float a_sideSign;
void main() {
  vec2 pos = a_pos + vec2(-a_direction.y, a_direction.x) * a_sideSign * u_halfWidth;
  gl_Position = u_mvp * vec4(pos, (a_height * u_riseFrac + ${ROUTE_LIFT_M}) * ${WORLD_PER_METRE}, 1.0);
}`

const ROUTE_FRAGMENT_GLSL = `#version 300 es
precision highp float;
uniform vec3 u_tint;
out vec4 fragColour;
void main() {
  fragColour = vec4(u_tint, 1.0);
}`

// ---------------------------------------------------------------------------
// 型別
// ---------------------------------------------------------------------------

type TileKey = `${number}/${number}`

/** 一磚已載入的資料，連同其 GPU 資源（未上傳時為 null）。 */
interface TileData {
  column: number
  row: number
  /** 頂點高度所參照的遊戲內基準高度。 */
  baseHeight: number
  /** 每個高度層的結束頂點序號。 */
  levelEnds: Uint32Array
  vertexWords: Uint16Array
  /** 路面三角形按格子的索引，第一次查詢時才建立。 */
  cellIndex: { offsets: Uint32Array; triangles: Uint32Array } | null
  vao: WebGLVertexArrayObject | null
  vbo: WebGLBuffer | null
}

/** 路線圖層的 GPU 狀態。 */
interface RouteGlState {
  program: WebGLProgram
  uniforms: Record<string, WebGLUniformLocation | null>
  vao: WebGLVertexArrayObject
  vbo: WebGLBuffer
}

export interface RaisedRoads {
  /** 維持畫面周邊磚塊的載入；每幀呼叫，內部自行節流。 */
  update(now: number): void
  surfaceAt: SurfaceAt
  /** 磚塊增減時改變：surfaceAt 的答案可能隨之不同，呼叫方據此判斷要否重查。 */
  tilesChanged(): number
  /** 顯示立體道路，或只留平面地圖。 */
  setShown(shown: boolean): void
  /** 交出落在高架路上的路線段落，待路線圖層繪製。 */
  showRoute(lines: readonly RaisedLine[]): void
  /** 某點上方 height 米處，投影到螢幕後離地面投影多遠（CSS 像素）。 */
  screenLift(x: number, z: number, height: number): [number, number]
}

// ---------------------------------------------------------------------------
// 幾何與 WebGL 小工具
// ---------------------------------------------------------------------------

/** 遊戲地面座標 (x, z) 換算成 MapLibre 世界座標（兩軸皆 0 至 1）。 */
function gameToWorld(x: number, z: number): [number, number] {
  const latitude = (-z / METRES_PER_DEGREE) * (Math.PI / 180)
  return [(x / METRES_PER_DEGREE + 180) / 360, 0.5 - Math.log(Math.tan(Math.PI / 4 + latitude / 2)) / (2 * Math.PI)]
}

/**
 * 把主投影矩陣改寫成「以 (x, y) 為原點、單位為磚寬」的版本，
 * 令頂點座標只需用磚內小數表示，精度不被大座標吃掉。
 */
function tileMatrix(main: ArrayLike<number>, x: number, y: number): Float32Array {
  const matrix = new Float32Array(16)
  for (let i = 0; i < 4; i++) {
    matrix[i] = main[i] / GRID
    matrix[4 + i] = main[4 + i] / GRID
    matrix[8 + i] = main[8 + i]
    matrix[12 + i] = (main[i] * x + main[4 + i] * y) / GRID + main[12 + i]
  }
  return matrix
}

/** 編譯並連結一對著色器，回傳程式物件。 */
function buildProgram(
  gl: WebGLRenderingContext | WebGL2RenderingContext,
  vertexSource: string,
  fragmentSource: string,
): WebGLProgram {
  const program = gl.createProgram()
  const stages = [
    [gl.VERTEX_SHADER, vertexSource],
    [gl.FRAGMENT_SHADER, fragmentSource],
  ] as const
  for (const [kind, source] of stages) {
    const shader = gl.createShader(kind)!
    gl.shaderSource(shader, source)
    gl.compileShader(shader)
    gl.attachShader(program, shader)
  }
  gl.linkProgram(program)
  return program
}

/** 一次過查好一批 uniform 的位置，之後以名稱取用。 */
function uniformMap(
  gl: WebGLRenderingContext | WebGL2RenderingContext,
  program: WebGLProgram,
  names: string[],
): Record<string, WebGLUniformLocation | null> {
  return Object.fromEntries(names.map((name) => [name, gl.getUniformLocation(program, name)]))
}

/** 啟用一個頂點屬性並描述其在交錯緩衝中的佈局。 */
function enableAttribute(
  gl: WebGL2RenderingContext,
  location: number,
  size: number,
  type: number,
  normalized: boolean,
  stride: number,
  offset: number,
) {
  gl.enableVertexAttribArray(location)
  gl.vertexAttribPointer(location, size, type, normalized, stride, offset)
}

/**
 * 繪製前的 GL 狀態：在地圖之上落筆，讀建築留下的深度作遮擋判斷，
 * 但不寫回深度，免得之後的圖層被這層切走。
 */
function prepareGlState(gl: WebGL2RenderingContext) {
  gl.disable(gl.CULL_FACE)
  gl.disable(gl.STENCIL_TEST)
  gl.enable(gl.BLEND)
  gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA)
  gl.enable(gl.DEPTH_TEST)
  gl.depthFunc(gl.LEQUAL)
  gl.depthMask(false)
}

/** 把無符號 16 位元字還原成有符號值（高度欄位以此方式打包）。 */
function signedWord(word: number): number {
  return (word << 16) >> 16
}

/** 磚塊鍵名，索引檔與快取共用同一格式。 */
function tileKeyOf(column: number, row: number): TileKey {
  return `${column}/${row}`
}

// ---------------------------------------------------------------------------
// 磚內空間索引
// ---------------------------------------------------------------------------

/**
 * 為一磚建立「格子 → 路面三角形」的索引，令 surfaceAt 只需檢查附近的三角形。
 * 側面與其下方的面不入索引：要找的是最上面那條路的高度。
 * 以兩遍掃描完成：第一遍數每格有多少三角形，前綴和後第二遍填入。
 */
function buildCellIndex(tile: TileData): NonNullable<TileData['cellIndex']> {
  const words = tile.vertexWords
  const triangleCount = tile.levelEnds[LEVELS - 1] / 3
  const offsets = new Uint32Array(CELL_GRID * CELL_GRID + 1)

  const visitCells = (visit: (cell: number, triangle: number) => void) => {
    for (let triangle = 0; triangle < triangleCount; triangle++) {
      const first = triangle * 3 * STRIDE_WORDS
      if ((words[first + 4] >> 8) & 7) continue
      const corners = [first, first + STRIDE_WORDS, first + 2 * STRIDE_WORDS]
      const cellLow = (axis: number) =>
        Math.floor(Math.min(words[corners[0] + axis], words[corners[1] + axis], words[corners[2] + axis]) / CELL_SPAN)
      const cellHigh = (axis: number) =>
        Math.floor(Math.max(words[corners[0] + axis], words[corners[1] + axis], words[corners[2] + axis]) / CELL_SPAN)
      for (let cellY = cellLow(1); cellY <= cellHigh(1); cellY++) {
        for (let cellX = cellLow(0); cellX <= cellHigh(0); cellX++) {
          visit(cellX + cellY * CELL_GRID, triangle)
        }
      }
    }
  }

  visitCells((cell) => offsets[cell + 1]++)
  for (let cell = 0; cell < CELL_GRID * CELL_GRID; cell++) offsets[cell + 1] += offsets[cell]
  const writeAt = offsets.slice()
  const triangles = new Uint32Array(offsets[CELL_GRID * CELL_GRID])
  visitCells((cell, triangle) => {
    triangles[writeAt[cell]++] = triangle
  })
  return { offsets, triangles }
}

// ---------------------------------------------------------------------------
// 主工廠
// ---------------------------------------------------------------------------

/** 建立立體道路圖層：檔案在 address 之下，配色由 appearance() 即時提供。 */
export function raisedRoads(map: maplibregl.Map, address: string, appearance: () => Appearance): RaisedRoads {
  const cache = new Map<TileKey, TileData>()
  const inFlight = new Set<TileKey>()
  let catalogue: Set<TileKey> | null = null
  let lastScan = -Infinity
  let glContext: WebGL2RenderingContext | null = null
  let roadProgram: WebGLProgram | null = null
  let roadUniforms: Record<string, WebGLUniformLocation | null> = {}
  let roadAttributes: Record<string, number> = {}
  let revision = 0
  let shown = true
  let mainMatrix: ArrayLike<number> | null = null
  let routeGl: RouteGlState | null = null
  let routeLines: readonly RaisedLine[] = []
  let routeDirty = false
  /** 路線各段在緩衝中的起訖，以及緩衝座標的原點（以磚寬計）。 */
  let routeRuns: { first: number; count: number }[] = []
  let routeOrigin: [number, number] = [0, 0]

  // --- 索引與磚塊載入 -------------------------------------------------------

  const fetchCatalogue = (attempt: number) => {
    void fetch(`${address}/index.json`, { signal: AbortSignal.timeout(15_000) })
      .then((response) => {
        if (!response.ok) throw new Error(String(response.status))
        return response.json() as Promise<[number, number][]>
      })
      .then((list) => {
        catalogue = new Set(list.map(([column, row]) => tileKeyOf(column, row)))
        lastScan = -Infinity
      })
      .catch(() => {
        // 暫時性失敗（地圖仍在建置、檔案服務未就緒）要重試，
        // 不要一次失敗便令整個圖層消失到重新整理為止。
        if (attempt < 3) setTimeout(() => fetchCatalogue(attempt + 1), 5000 * (attempt + 1))
        else catalogue = new Set()
      })
  }
  fetchCatalogue(0)

  function fetchTile(key: TileKey, column: number, row: number) {
    inFlight.add(key)
    void fetch(`${address}/${column}/${row}.bin`, { signal: AbortSignal.timeout(15_000) })
      .then((response) =>
        response.ok && response.body
          ? new Response(response.body.pipeThrough(new DecompressionStream('gzip'))).arrayBuffer()
          : null,
      )
      .then((bytes) => {
        // 檔案內容與檔頭宣稱不符便整磚棄用：數目錯亂的頂點資料足以弄丟 GPU context。
        const intact =
          bytes &&
          bytes.byteLength >= HEADER_SIZE &&
          new DataView(bytes).getUint32(0, true) * STRIDE_BYTES === bytes.byteLength - HEADER_SIZE
        if (!intact) {
          catalogue?.delete(key)
          return
        }
        const levelEnds = new Uint32Array(bytes.slice(8, HEADER_SIZE))
        const baseHeight = new DataView(bytes).getFloat32(4, true)
        const vertexWords = new Uint16Array(bytes, HEADER_SIZE)
        cache.set(key, {
          column,
          row,
          baseHeight,
          levelEnds,
          vertexWords,
          cellIndex: null,
          vao: null,
          vbo: null,
        })
        setFlatCopy(column, row, shown)
        revision++
        map.triggerRepaint()
      })
      .catch(() => catalogue?.delete(key))
      .finally(() => inFlight.delete(key))
  }

  /**
   * 收起或放回平面地圖上與某磚重疊的路段副本。
   * 從高架路底下穿過的路段不屬於該磚，不受影響。
   */
  function setFlatCopy(column: number, row: number, raised: boolean) {
    if (!map.getSource(SURFACE_SOURCE)) return
    const id = column * GRID + row + 1
    for (const sourceLayer of ['surface', 'surface_edge']) {
      map.setFeatureState({ source: SURFACE_SOURCE, sourceLayer, id }, { raised })
    }
  }

  function evictTile(key: TileKey, tile: TileData) {
    if (glContext && tile.vbo) glContext.deleteBuffer(tile.vbo)
    if (glContext && tile.vao) glContext.deleteVertexArray(tile.vao)
    cache.delete(key)
    setFlatCopy(tile.column, tile.row, false)
    revision++
  }

  // --- 高度查詢 -------------------------------------------------------------

  const surfaceAt: SurfaceAt = (x, z, near, reach) => {
    if (!shown) return null
    const world = gameToWorld(x, z)
    let best: { drawn: number; game: number } | null = null
    let tolerance = reach
    for (const tile of cache.values()) {
      const u = ((world[0] * GRID - tile.column + OVERHANG) / (1 + 2 * OVERHANG)) * 65535
      const v = ((world[1] * GRID - tile.row + OVERHANG) / (1 + 2 * OVERHANG)) * 65535
      if (u < 0 || v < 0 || u >= 65535 || v >= 65535) continue
      tile.cellIndex ??= buildCellIndex(tile)
      const { offsets, triangles } = tile.cellIndex
      const words = tile.vertexWords
      const cell = Math.floor(u / CELL_SPAN) + Math.floor(v / CELL_SPAN) * CELL_GRID
      for (let i = offsets[cell]; i < offsets[cell + 1]; i++) {
        const a = triangles[i] * 3 * STRIDE_WORDS
        const b = a + STRIDE_WORDS
        const c = a + 2 * STRIDE_WORDS
        const ax = words[a]
        const ay = words[a + 1]
        const bx = words[b]
        const by = words[b + 1]
        const cx = words[c]
        const cy = words[c + 1]
        const determinant = (bx - ax) * (cy - ay) - (cx - ax) * (by - ay)
        if (determinant === 0) continue
        const weightB = ((u - ax) * (cy - ay) - (cx - ax) * (v - ay)) / determinant
        const weightC = ((bx - ax) * (v - ay) - (u - ax) * (by - ay)) / determinant
        const weightA = 1 - weightB - weightC
        if (weightA < 0 || weightB < 0 || weightC < 0) continue
        const game =
          tile.baseHeight +
          (signedWord(words[a + 3]) * weightA +
            signedWord(words[b + 3]) * weightB +
            signedWord(words[c + 3]) * weightC) /
            10
        if (Math.abs(game - near) > tolerance) continue
        tolerance = Math.abs(game - near)
        best = { drawn: (words[a + 2] * weightA + words[b + 2] * weightB + words[c + 2] * weightC) / 100, game }
      }
    }
    return best
  }

  /** 快取中落在目前畫面範圍內的磚：畫面外的不必畫。 */
  function tilesInView(): TileData[] {
    const bounds = map.getBounds()
    const [west, north] = gameToWorld(bounds.getWest() * METRES_PER_DEGREE, -bounds.getNorth() * METRES_PER_DEGREE)
    const [east, south] = gameToWorld(bounds.getEast() * METRES_PER_DEGREE, -bounds.getSouth() * METRES_PER_DEGREE)
    const visible: TileData[] = []
    for (const tile of cache.values()) {
      const x = tile.column / GRID
      const y = tile.row / GRID
      const extent = (1 + OVERHANG) / GRID
      if (x + extent >= west && x - OVERHANG / GRID <= east && y + extent >= north && y - OVERHANG / GRID <= south) {
        visible.push(tile)
      }
    }
    return visible
  }

  /** 目前縮放下，高架路升起了全高的幾分之幾。 */
  function riseFraction(zoom: number): number {
    return Math.min(Math.max((zoom - RISE_RANGE[0]) / (RISE_RANGE[1] - RISE_RANGE[0]), 0), 1)
  }

  function screenLift(x: number, z: number, height: number): [number, number] {
    if (!mainMatrix || height <= 0) return [0, 0]
    const m = mainMatrix
    const [wx, wy] = gameToWorld(x, z)
    const project = (up: number): [number, number] => {
      const w = m[3] * wx + m[7] * wy + m[11] * up + m[15]
      return [(m[0] * wx + m[4] * wy + m[8] * up + m[12]) / w, (m[1] * wx + m[5] * wy + m[9] * up + m[13]) / w]
    }
    const ground = project(0)
    const lifted = project(height * riseFraction(map.getZoom()) * WORLD_PER_METRE)
    const { clientWidth, clientHeight } = map.getCanvas()
    return [((lifted[0] - ground[0]) / 2) * clientWidth, (-(lifted[1] - ground[1]) / 2) * clientHeight]
  }

  // --- 路線段落 -------------------------------------------------------------

  function showRoute(lines: readonly RaisedLine[]) {
    if (lines.length === 0 && routeLines.length === 0) return
    routeLines = lines
    routeDirty = true
    map.triggerRepaint()
  }

  /**
   * 把路線段落寫入緩衝：每點兩個頂點（左右各一），
   * 欄位依次為 x、y、高度、行進方向 (x, y)、左右標記。
   */
  function uploadRoute(gl: WebGL2RenderingContext, buffer: WebGLBuffer) {
    routeDirty = false
    routeRuns = []
    const lines = routeLines.filter((line) => line.length > 1)
    if (lines.length === 0) return
    const origin = gameToWorld(lines[0][0][0], lines[0][0][1]).map((part) => part * GRID)
    routeOrigin = [origin[0], origin[1]]
    const data = new Float32Array(lines.reduce((sum, line) => sum + line.length, 0) * 2 * 6)
    let vertex = 0
    for (const line of lines) {
      routeRuns.push({ first: vertex, count: line.length * 2 })
      const placed = line.map(([x, z]) => gameToWorld(x, z).map((part, i) => part * GRID - origin[i]))
      line.forEach(([, , height], index) => {
        const before = placed[Math.max(index - 1, 0)]
        const after = placed[Math.min(index + 1, line.length - 1)]
        const wayX = after[0] - before[0]
        const wayY = after[1] - before[1]
        const length = Math.hypot(wayX, wayY) || 1
        for (const sideSign of [-1, 1]) {
          data.set([placed[index][0], placed[index][1], height, wayX / length, wayY / length, sideSign], vertex * 6)
          vertex++
        }
      })
    }
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer)
    gl.bufferData(gl.ARRAY_BUFFER, data, gl.DYNAMIC_DRAW)
  }

  // --- 載入排程 -------------------------------------------------------------

  function update(now: number) {
    if (now - lastScan < SCAN_INTERVAL_MS || !catalogue || !shown || map.getZoom() < RISE_RANGE[0]) return
    lastScan = now
    const { lng, lat } = map.getCenter()
    const centre: [number, number] = [
      ((lng + 180) / 360) * GRID,
      (0.5 - Math.log(Math.tan(Math.PI / 4 + (lat * Math.PI) / 360)) / (2 * Math.PI)) * GRID,
    ]
    // 磚與畫面中心的距離平方；磚本身有寬度，貼著中心的磚距離為零。
    const squaredGap = (column: number, row: number) =>
      Math.max(column - centre[0], centre[0] - column - 1, 0) ** 2 +
      Math.max(row - centre[1], centre[1] - row - 1, 0) ** 2
    const missing: [number, TileKey, number, number][] = []
    for (let column = Math.floor(centre[0] - LOAD_RADIUS); column <= centre[0] + LOAD_RADIUS; column++) {
      for (let row = Math.floor(centre[1] - LOAD_RADIUS); row <= centre[1] + LOAD_RADIUS; row++) {
        const key = tileKeyOf(column, row)
        if (
          catalogue.has(key) &&
          !cache.has(key) &&
          !inFlight.has(key) &&
          squaredGap(column, row) <= LOAD_RADIUS ** 2
        ) {
          missing.push([squaredGap(column, row), key, column, row])
        }
      }
    }
    // 最近的先載；同距者保持掃描次序（排序穩定）。
    missing.sort((a, b) => a[0] - b[0])
    for (const [, key, column, row] of missing.slice(0, Math.max(MAX_PARALLEL - inFlight.size, 0))) {
      fetchTile(key, column, row)
    }
    if (cache.size > KEEP_LIMIT) {
      for (const [key, tile] of cache) {
        if (squaredGap(tile.column, tile.row) > LOAD_RADIUS ** 2) evictTile(key, tile)
      }
    }
  }

  // --- 繪製 -----------------------------------------------------------------

  function uploadTile(gl: WebGL2RenderingContext, tile: TileData) {
    tile.vao = gl.createVertexArray()
    tile.vbo = gl.createBuffer()
    gl.bindVertexArray(tile.vao)
    gl.bindBuffer(gl.ARRAY_BUFFER, tile.vbo)
    gl.bufferData(gl.ARRAY_BUFFER, tile.vertexWords, gl.STATIC_DRAW)
    const bind = (name: string, size: number, type: number, normalized: boolean, offset: number) =>
      enableAttribute(gl, roadAttributes[name], size, type, normalized, STRIDE_BYTES, offset)
    bind('a_pos', 2, gl.UNSIGNED_SHORT, true, 0)
    bind('a_height', 1, gl.UNSIGNED_SHORT, false, 4)
    bind('a_outward', 2, gl.BYTE, true, 6)
    bind('a_paletteIdx', 1, gl.UNSIGNED_BYTE, false, 8)
    bind('a_marks', 1, gl.UNSIGNED_BYTE, false, 9)
  }

  const roadLayer: CustomLayerInterface = {
    id: RAISED_LAYER,
    type: 'custom',
    renderingMode: '3d',
    onAdd(_, gl) {
      glContext = gl as WebGL2RenderingContext
      // 若是 context 遺失後重建，舊 context 裏的資源已不存在，全部作廢待重新上傳。
      for (const tile of cache.values()) {
        tile.vao = null
        tile.vbo = null
      }
      roadProgram = buildProgram(gl, ROAD_VERTEX_GLSL, ROAD_FRAGMENT_GLSL)
      roadUniforms = uniformMap(gl, roadProgram, [
        'u_mvp',
        'u_riseFrac',
        'u_stage',
        'u_shadowSlope',
        'u_palette',
        'u_sideTint',
        'u_waterTint',
        'u_edgePad',
        'u_cameraDir',
      ])
      for (const name of ['a_pos', 'a_height', 'a_outward', 'a_paletteIdx', 'a_marks']) {
        roadAttributes[name] = gl.getAttribLocation(roadProgram, name)
      }
    },
    render(raw, args: CustomRenderMethodInput) {
      const gl = raw as WebGL2RenderingContext
      const zoom = map.getZoom()
      mainMatrix = args.defaultProjectionData.mainMatrix
      if (zoom < RISE_RANGE[0] || !roadProgram || cache.size === 0) return
      const colours = raisedColours(appearance(), zoom)
      const visible = tilesInView()
      gl.useProgram(roadProgram)
      gl.uniform1f(roadUniforms.u_riseFrac, riseFraction(zoom))
      gl.uniform2f(roadUniforms.u_shadowSlope, SHADOW_SLOPE[0], SHADOW_SLOPE[1])
      gl.uniform3fv(roadUniforms.u_palette, colours.kinds.flat())
      gl.uniform3fv(roadUniforms.u_sideTint, colours.side)
      gl.uniform3fv(roadUniforms.u_waterTint, colours.water)
      const bearing = (map.getBearing() * Math.PI) / 180
      gl.uniform2f(roadUniforms.u_cameraDir, -Math.sin(bearing), Math.cos(bearing))
      gl.uniform1f(roadUniforms.u_edgePad, (colours.past * GRID) / (512 * 2 ** zoom))
      prepareGlState(gl)
      for (const tile of visible) {
        if (!tile.vao) uploadTile(gl, tile)
      }
      const aimAt = (tile: TileData) => {
        gl.uniformMatrix4fv(
          roadUniforms.u_mvp,
          false,
          tileMatrix(args.defaultProjectionData.mainMatrix, tile.column, tile.row),
        )
        gl.bindVertexArray(tile.vao)
      }
      // 先補水面，再落影子。
      for (const pass of [PASS_WATER, PASS_SHADOW]) {
        gl.uniform1f(roadUniforms.u_stage, pass)
        for (const tile of visible) {
          aimAt(tile)
          gl.drawArrays(gl.TRIANGLES, 0, tile.levelEnds[LEVELS - 1])
        }
      }
      // 路面逐高度層跨磚推進，令越過磚界的高路在鄰磚之上仍然壓得住。
      gl.uniform1f(roadUniforms.u_stage, PASS_ROAD)
      for (let level = 0; level < LEVELS; level++) {
        for (const tile of visible) {
          const from = level === 0 ? 0 : tile.levelEnds[level - 1]
          const count = tile.levelEnds[level] - from
          if (count === 0) continue
          aimAt(tile)
          gl.drawArrays(gl.TRIANGLES, from, count)
        }
      }
      gl.bindVertexArray(null)
    },
  }

  const routeLayer: CustomLayerInterface = {
    id: RAISED_ROUTE_LAYER,
    type: 'custom',
    renderingMode: '3d',
    onAdd(_, raw) {
      const gl = raw as WebGL2RenderingContext
      const program = buildProgram(gl, ROUTE_VERTEX_GLSL, ROUTE_FRAGMENT_GLSL)
      const vao = gl.createVertexArray()
      const vbo = gl.createBuffer()
      gl.bindVertexArray(vao)
      gl.bindBuffer(gl.ARRAY_BUFFER, vbo)
      const bind = (name: string, size: number, offset: number) =>
        enableAttribute(gl, gl.getAttribLocation(program, name), size, gl.FLOAT, false, 24, offset)
      bind('a_pos', 2, 0)
      bind('a_height', 1, 8)
      bind('a_direction', 2, 12)
      bind('a_sideSign', 1, 20)
      gl.bindVertexArray(null)
      routeGl = {
        program,
        uniforms: uniformMap(gl, program, ['u_mvp', 'u_riseFrac', 'u_halfWidth', 'u_tint']),
        vao,
        vbo,
      }
      routeDirty = true
    },
    render(raw, args: CustomRenderMethodInput) {
      const gl = raw as WebGL2RenderingContext
      if (!routeGl) return
      if (routeDirty) uploadRoute(gl, routeGl.vbo)
      if (routeRuns.length === 0) return
      const zoom = map.getZoom()
      const colours = routeColours(appearance())
      // 與 MapLibre 畫線一致：線寬落在地面上，隨距離收窄。
      const tilesPerPixel = GRID / (512 * 2 ** zoom)
      gl.useProgram(routeGl.program)
      gl.uniformMatrix4fv(
        routeGl.uniforms.u_mvp,
        false,
        tileMatrix(args.defaultProjectionData.mainMatrix, routeOrigin[0], routeOrigin[1]),
      )
      gl.uniform1f(routeGl.uniforms.u_riseFrac, riseFraction(zoom))
      gl.bindVertexArray(routeGl.vao)
      prepareGlState(gl)
      const strokes = [
        [colours.casing, routeWidth(zoom) + ROUTE_EDGE_PX],
        [colours.fill, routeWidth(zoom)],
      ] as const
      for (const [colour, width] of strokes) {
        gl.uniform3fv(routeGl.uniforms.u_tint, colour)
        gl.uniform1f(routeGl.uniforms.u_halfWidth, (width / 2) * tilesPerPixel)
        for (const { first, count } of routeRuns) gl.drawArrays(gl.TRIANGLE_STRIP, first, count)
      }
      gl.bindVertexArray(null)
    },
  }

  // --- 開關與掛載 -----------------------------------------------------------

  function applyShown() {
    if (map.getLayer(RAISED_LAYER)) map.setLayoutProperty(RAISED_LAYER, 'visibility', shown ? 'visible' : 'none')
    for (const tile of cache.values()) setFlatCopy(tile.column, tile.row, shown)
  }

  function setShown(next: boolean) {
    if (next === shown) return
    shown = next
    revision++
    lastScan = -Infinity
    applyShown()
  }

  // context 遺失後 MapLibre 重建樣式時不會帶回自訂圖層，要自行重新掛上。
  map.on('style.load', () => {
    map.addLayer(roadLayer, ROUTE_LOWEST_LAYER)
    map.addLayer(routeLayer, OVER_ROUTE_LAYER)
    applyShown()
  })

  return { update, surfaceAt, tilesChanged: () => revision, setShown, showRoute, screenLift }
}
