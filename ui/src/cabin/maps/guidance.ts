/**
 * 逐向導航指示：路線的下一個轉彎是甚麼、還有多遠。
 *
 * 轉彎清單由主機按遊戲本身的車道資料算出（只在真正有選擇的路口，
 * 用詞跟隨遊戲的語音導航）；每個路線節點帶有遊戲給的「由該節點到
 * 目的地」剩餘距離，貨車當前剩餘距離減去節點的剩餘距離，就是到
 * 該轉彎的距離——全部用遊戲自己的計距口徑，與其 GPS、貨單與行程
 * 顯示一致。遊戲地圖比例市區約 3:1、市外約 15–19:1，故市外距離
 * 倒數較快，這是刻意保留的遊戲數字，不換算成實際行駛米數。
 */

/** 轉彎種類：與遊戲語音導航的分類對應。 */
export type TurnKind =
  | 'slight-left'
  | 'left'
  | 'sharp-left'
  | 'slight-right'
  | 'right'
  | 'sharp-right'
  | 'u-turn'
  | 'keep-left'
  | 'keep-right'
  | 'exit-left'
  | 'exit-right'
  | 'roundabout'

/**
 * 路線的一個轉彎：在節點 `node` 進入的路口發生，`turn` 為種類，
 * `angle` 為轉向角度（度，右轉為正），`exit` 為圓環出口序號
 * （非圓環時 null）。
 */
export interface Maneuver {
  node: number
  turn: TurnKind
  angle: number
  exit: number | null
}

/** 掉頭門檻（度）：出口方向與來路相差達此角度，即原路折返。與主機
 * crates/mapdata junctions.rs 的 SHARP 同值，兩邊須一致。 */
export const U_TURN_WITHIN = 165

/**
 * 顯示用轉向種類：經圓環原路折返（出口方向幾乎與來路相反）是掉頭，
 * 不是「圓環走第 N 個出口」——司機要做的是掉頭。主機已如此判定，
 * 這裡再守一層，舊主機資料也不會說錯。真圓環出口（角度未達門檻）不變。
 */
export function shownTurn(maneuver: Maneuver): TurnKind {
  const foldedBack = maneuver.turn === 'roundabout' && Math.abs(maneuver.angle) >= U_TURN_WITHIN
  return foldedBack ? 'u-turn' : maneuver.turn
}

/** 下一步要做甚麼：一個轉彎，或抵達目的地。 */
export type Step = { kind: 'turn'; maneuver: Maneuver } | { kind: 'arrive' }

/** 一次導航指示：下一步、距離，以及緊隨其後的再下一步（如有）。 */
export interface Guidance {
  step: Step
  /** 到下一步的距離，米（遊戲計距口徑）。 */
  distance: number
  /** 緊貼在下一步之後的再下一步（遊戲的「……然後」），不夠近時 null。 */
  then: Step | null
}

/** 再下一步與下一步相距不超過此距離（米，遊戲計距）時，一併顯示。 */
export const THEN_WITHIN = 400

/** 「抵達」步驟的共用實例，避免每次新建。 */
const ARRIVE_STEP: Step = { kind: 'arrive' }

/** 把一個轉彎包裝成導航步驟。 */
function turnStep(maneuver: Maneuver): Step {
  return { kind: 'turn', maneuver }
}

/**
 * 由貨車當前剩餘距離 `distanceLeft` 與節點剩餘距離，算到某轉彎的
 * 距離；已駛入路口（算出負數）時夾為 0，即「現在」。
 */
function distanceToManeuver(distances: readonly number[], maneuver: Maneuver, distanceLeft: number): number {
  return Math.max(0, distanceLeft - (distances[maneuver.node] ?? 0))
}

/**
 * 計算當前導航指示：`distances` 為各節點到目的地的剩餘距離，
 * `maneuvers` 為按路線次序排列的轉彎，`next` 為貨車前方的節點，
 * `distanceLeft` 為貨車當前剩餘距離。無路線（剩餘距離非正或無
 * 節點）時回傳 null。轉彎在貨車完全駛出其路口前一直是下一步
 * （駛入期間距離為 0，顯示「現在」）；其後一步若在 `THEN_WITHIN`
 * 之內，一併作為 `then` 顯示，最後一個轉彎之後的「然後」是抵達。
 */
export function guidanceOf(
  distances: readonly number[],
  maneuvers: readonly Maneuver[],
  next: number,
  distanceLeft: number,
): Guidance | null {
  if (distanceLeft <= 0 || distances.length === 0) return null
  // 保留剛駛入的路口：節點在 next 前一位的轉彎仍算下一步。
  const remaining = maneuvers.filter((maneuver) => maneuver.node >= next - 1)
  const [nextManeuver, followingManeuver] = remaining
  if (!nextManeuver) return { step: ARRIVE_STEP, distance: distanceLeft, then: null }
  const nextDistance = distanceToManeuver(distances, nextManeuver, distanceLeft)
  const followingStep: Step = followingManeuver ? turnStep(followingManeuver) : ARRIVE_STEP
  const followingGap = followingManeuver ? distanceToManeuver(distances, followingManeuver, distanceLeft) : distanceLeft
  return {
    step: turnStep(nextManeuver),
    distance: nextDistance,
    then: followingGap - nextDistance <= THEN_WITHIN ? followingStep : null,
  }
}

/** 距離在此之內（米）視為「現在」。 */
export const NOW_WITHIN = 30

/**
 * 把當前導航指示寫成一行日誌文字：路線編號與規模、前方節點與
 * 剩餘距離、選中的下一步轉彎（連同該節點自身的剩餘距離），以及
 * 畫面上顯示的距離（或「now」）。供排查導航顯示問題時對照。
 */
export function guidanceLine(
  route: { id: number; distances: readonly number[]; maneuvers: readonly Maneuver[] },
  next: number,
  distanceLeft: number,
): string {
  const current = guidanceOf(route.distances, route.maneuvers, next, distanceLeft)
  const routeSummary = `route ${route.id}: ${route.distances.length} nodes, ${route.maneuvers.length} turns`
  const positionNote = `node ahead ${next}, distance left ${Math.round(distanceLeft)} m (the game's telemetry)`
  if (!current) return `${routeSummary}; ${positionNote}; no guidance shown`
  const nextStep = current.step
  const ownDistanceLeft = (node: number) => Math.round(route.distances[node] ?? -1)
  const turnNote =
    nextStep.kind === 'turn'
      ? `${nextStep.maneuver.turn} at node ${nextStep.maneuver.node} (its own distance left ${ownDistanceLeft(nextStep.maneuver.node)} m)`
      : 'arriving'
  const shownDistance = current.distance < NOW_WITHIN ? 'now' : `${Math.round(current.distance)} m`
  return `${routeSummary}; ${positionNote}; next: ${turnNote}; shown: ${shownDistance}`
}
