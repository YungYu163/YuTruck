import type { MusicPlayer } from './musicWithGame'

/**
 * 音樂跟隨遊戲進出的淡入淡出：離開時淡出再暫停，回來時恢復播放再淡入。
 * 淡的只是當下送出的實際音量，玩家自己選定的音量（及其滑桿）不動；
 * 淡完或暫停後，把實際音量還原回選定值，下次播放不會無聲或忽大忽小。
 */

const TICK_MS = 30
const OUT_MS = 500
const IN_MS = 300
/** 恢復播放後等它真的出聲的上限；等不到也把音量還原，不讓它一直無聲。 */
const START_WAIT_MS = 2000

/**
 * 每個播放器一份狀態：上次淡到哪裡、正在跑的淡變如何停、
 * 以及「等它出聲才淡入」的等待如何取消。三者同屬一個播放器，故放同一格。
 * 新的淡變或停止指令進來時，先取代舊的，同一播放器永遠只有一份在進行。
 */
interface Slot {
  level?: number
  haltRun?: () => void
  cancelWait?: () => void
}

const slots = new Map<string, Slot>()

function slotOf(key: string): Slot {
  let slot = slots.get(key)
  if (!slot) {
    slot = {}
    slots.set(key, slot)
  }
  return slot
}

/** 該播放器上次被淡到的音量；淡變正常走完或被停止後不再保留。 */
export function levelOf(key: string): number | undefined {
  return slots.get(key)?.level
}

/** 取代該播放器進行中的淡變與等待（兩者的完成回呼都不會被呼叫）。 */
function supersede(slot: Slot): void {
  slot.haltRun?.()
  slot.cancelWait?.()
}

/**
 * 把音量由 `from` 線性淡到 `to`（0 至 1），歷時 `ms`，每 30ms 送一步，
 * 起點立即送出；走完後呼叫 `done`。同播放器未走完的舊淡變就此停在半途。
 */
export function fade(
  key: string,
  send: (share: number) => void,
  from: number,
  to: number,
  ms: number,
  done?: () => void,
): void {
  const slot = slotOf(key)
  supersede(slot)
  const beganAt = performance.now()
  const emit = (share: number) => {
    slot.level = share
    send(share)
  }
  const halt = () => {
    clearInterval(timer)
    if (slot.haltRun === halt) slot.haltRun = undefined
  }
  const timer = setInterval(() => {
    const ratio = Math.min(1, (performance.now() - beganAt) / ms)
    emit(from + (to - from) * ratio)
    if (ratio < 1) return
    halt()
    slot.level = undefined
    done?.()
  }, TICK_MS)
  // 先登記再送起點：送出途中若有新指令進來，能正確取代這一次。
  slot.haltRun = halt
  emit(from)
}

/** 停掉該播放器的淡變或等待，並忘記它停留的音量（下次送出的就是選定音量）。 */
export function stopFade(key: string): void {
  const slot = slots.get(key)
  if (!slot) return
  supersede(slot)
  slot.level = undefined
}

/**
 * 離開遊戲：500ms 淡出，靜音後暫停，再把音量還原（暫停中聽不到）。
 * 沒有可淡的音量就直接暫停；若已靜音（剛回來、還在等出聲），
 * 取消等待、立即暫停並還原音量，不再白等一段淡出。
 */
export function fadeOutAndPause(player: MusicPlayer): void {
  const chosen = player.volume()
  if (chosen === null || chosen <= 0) {
    player.pauseHere()
    return
  }
  const from = levelOf(player.name) ?? chosen
  if (from <= 0) {
    stopFade(player.name)
    player.pauseHere()
    player.sendVolume(chosen)
    return
  }
  fade(player.name, player.sendVolume, from, 0, OUT_MS, () => {
    player.pauseHere()
    player.sendVolume(chosen)
  })
}

/**
 * 回到遊戲：恢復播放，等它真的開始播才用 300ms 淡入到選定音量。
 * 若淡出還未走完便回來（仍在播），直接由目前音量淡回去，不重播。
 * 沒有可淡的音量就直接恢復。等待期間若又有新指令（再離開、按鍵），
 * 等待即取消，免得遲來的淡入推翻新指令。
 */
export function playAndFadeIn(player: MusicPlayer): void {
  const chosen = player.volume()
  if (chosen === null || chosen <= 0) {
    stopFade(player.name)
    player.resumeHere()
    return
  }
  if (player.playingHere()) {
    fade(player.name, player.sendVolume, levelOf(player.name) ?? chosen, chosen, IN_MS)
    return
  }

  const slot = slotOf(player.name)
  stopFade(player.name)
  slot.level = 0
  player.sendVolume(0)

  let settled = false
  let unsubscribe: () => void = () => {}
  let timer: ReturnType<typeof setTimeout> | undefined
  const cancel = () => {
    if (settled) return
    settled = true
    unsubscribe()
    if (timer !== undefined) clearTimeout(timer)
    if (slot.cancelWait === cancel) slot.cancelWait = undefined
  }
  const begin = () => {
    if (settled) return
    cancel()
    fade(player.name, player.sendVolume, 0, chosen, IN_MS)
  }
  // 先訂閱、後叫它播：有些播放器在被叫播的當下就同步回報開始，
  // 訂閱晚了便錯過，只能等滿上限才淡入，音樂會遲遲不回來。
  unsubscribe = player.subscribe((started) => {
    if (started) begin()
  })
  timer = setTimeout(begin, START_WAIT_MS)
  if (settled) {
    // 訂閱當下已同步回報開始：清掉剛登記的訂閱與計時，不留殘餘。
    unsubscribe()
    clearTimeout(timer)
  } else {
    slot.cancelWait = cancel
  }
  player.resumeHere()
}
