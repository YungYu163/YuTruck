/**
 * 設定儲存佇列（第 7 批收尾，獨立重寫）。
 * 儲存逐一按次序執行：快速連續切換時，較舊的儲存不會
 * 蓋過較新的值；單次失敗不會堵住之後的儲存。
 */
export class SerialQueue {
  private gate: Promise<void> = Promise.resolve()

  run<T>(task: () => Promise<T>): Promise<T> {
    const outcome = this.gate.then(task, task)
    this.gate = outcome.then(
      () => undefined,
      () => undefined,
    )
    return outcome
  }
}
