import { isInHost, type PlannedRoute, postToHost, type RouteAction, type RouteAnswer } from '../../shared/host'

/**
 * 改路線的請求通道：頁面把請求交給主機，主機轉交遊戲外掛程式，
 * 由外掛程式按遊戲地圖的方式把新途徑點交給遊戲的導航器
 * （crates/plugin/src/navigation.rs），遊戲的回應再沿原路返回。
 * 本檔負責配對請求與回應：每個請求帶一個遞增編號，主機回應時
 * 帶回同一編號，據此完成對應的 Promise。不在主機內（瀏覽器
 * 預覽）時沒有遊戲，一律回覆 `noAnswer` 或空結果。
 */

/**
 * 一類請求的待回應登記表：以請求編號對應完成回呼。主機回應到達
 * 時以 `settle` 觸發並移除登記；逾時則以 `fire` 觸發但保留登記，
 * 令遲到的真回應仍可被接收（Promise 已完成，再觸發無副作用）。
 */
class PendingRequests<T> {
  #callbacks = new Map<number, (value: T) => void>()

  register(id: number, callback: (value: T) => void): void {
    this.#callbacks.set(id, callback)
  }

  settle(id: number, value: T): void {
    this.#callbacks.get(id)?.(value)
    this.#callbacks.delete(id)
  }

  fire(id: number, value: T): void {
    this.#callbacks.get(id)?.(value)
  }
}

/** 全通道共用的請求編號計數器，四類請求共用同一編號空間。 */
let nextRequestId = 1

function allocateRequestId(): number {
  return nextRequestId++
}

// ── 更改遊戲 GPS 路線 ────────────────────────────────────────────────

const routeChanges = new PendingRequests<RouteAnswer>()

/**
 * 請遊戲更改其 GPS 路線：在節點 `node`（地圖節點 uid，十六進位）
 * 前往該處或加入停靠點，`action` 決定做法。回傳遊戲的回應；
 * 不在主機內時即時回覆 `noAnswer`。此請求不設逾時，等遊戲回應。
 */
export function changeRoute(action: RouteAction, node?: string): Promise<RouteAnswer> {
  if (!isInHost()) return Promise.resolve('noAnswer')
  const id = allocateRequestId()
  postToHost({ type: 'route', id, action, node })
  return new Promise((resolve) => routeChanges.register(id, resolve))
}

/** 主機的 `routeAnswer` 回應：完成它所回應的改路線請求。 */
export function receiveRouteAnswer(id: number, answer: RouteAnswer): void {
  routeChanges.settle(id, answer)
}

// ── 自家規劃路線與跟隨 ───────────────────────────────────────────────

const routePlans = new PendingRequests<PlannedRoute[]>()
const routeFollows = new PendingRequests<{ follows: boolean; answer: string }>()

/**
 * 請主機規劃自家路線：由貨車當前位置到節點 `node`（地圖節點 uid，
 * 十六進位；或到 `also`，若有路線以它作終點），供按下「出發」前
 * 讓玩家選擇，回傳請求編號（跟隨時要用）與路線清單。不在主機內、
 * 或地圖沒有路網圖（舊版建置）時回傳空清單，出發便直接交遊戲。
 * 8 秒無回應（無地圖、主機忙）同樣視為無路線可提供。
 */
export function planRoutes(node: string, also?: string): Promise<{ id: number; routes: PlannedRoute[] }> {
  if (!isInHost()) return Promise.resolve({ id: 0, routes: [] })
  const id = allocateRequestId()
  postToHost({ type: 'routes', id, node, also })
  return new Promise((resolve) => {
    routePlans.register(id, (routes) => resolve({ id, routes }))
    setTimeout(() => routePlans.fire(id, []), 8000)
  })
}

/**
 * 把請求 `id` 的第 `index` 條規劃路線交給遊戲的 GPS，回傳遊戲
 * 是否跟隨及回應字串；30 秒無回應視為不跟隨。不在主機內時即時
 * 回覆不跟隨。
 */
export function followRoute(id: number, index: number): Promise<{ follows: boolean; answer: string }> {
  if (!isInHost()) return Promise.resolve({ follows: false, answer: 'noAnswer' })
  postToHost({ type: 'follow', id, index })
  return new Promise((resolve) => {
    routeFollows.register(id, resolve)
    setTimeout(() => routeFollows.fire(id, { follows: false, answer: 'noAnswer' }), 30_000)
  })
}

/** 主機的 `routes` 回應：完成它所回應的規劃請求。 */
export function receiveRoutes(id: number, routes: PlannedRoute[]): void {
  routePlans.settle(id, routes)
}

/** 主機的 `followed` 回應：完成它所回應的跟隨請求。 */
export function receiveFollowed(id: number, follows: boolean, answer: string): void {
  routeFollows.settle(id, { follows, answer })
}

// ── 繞路代價查詢 ─────────────────────────────────────────────────────

const detourQueries = new PendingRequests<(number | null)[]>()

/**
 * 查詢在每個節點 `nodes`（地圖節點 uid，十六進位）停靠一趟，
 * 相比遊戲現行路線多花多少時間（秒，地圖地面口徑；null 為未知）。
 * 不在主機內或清單為空時全數回 null；6 秒無回應同樣全數回 null。
 */
export function askDetours(nodes: string[]): Promise<(number | null)[]> {
  if (!isInHost() || nodes.length === 0) return Promise.resolve(nodes.map(() => null))
  const id = allocateRequestId()
  postToHost({ type: 'detours', id, nodes })
  return new Promise((resolve) => {
    detourQueries.register(id, resolve)
    setTimeout(
      () =>
        detourQueries.fire(
          id,
          nodes.map(() => null),
        ),
      6000,
    )
  })
}

/** 主機的 `detours` 回應：完成它所回應的繞路查詢。 */
export function receiveDetours(id: number, seconds: (number | null)[]): void {
  detourQueries.settle(id, seconds)
}
