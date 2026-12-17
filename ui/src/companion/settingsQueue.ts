/**
 * Runs settings saves one at a time, in the order asked. Rapid toggles otherwise race: an older save can
 * land after a newer one and silently restore the old value on the next launch.
 */
export class SerialQueue {
  private tail: Promise<void> = Promise.resolve()

  run<T>(task: () => Promise<T>): Promise<T> {
    const result = this.tail.then(task, task)
    this.tail = result.then(
      () => undefined,
      () => undefined,
    )
    return result
  }
}
