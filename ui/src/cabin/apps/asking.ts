import { useEffect, useRef, useState } from 'react'

// 音樂應用向主機提問的共用通道：問題帶編號送出，答案按編號回來；
// 答過的先記在本節階段快取，返回頁面時直接沿用，需要最新資料時才重問。

export interface Asking<Q extends { ask: string }, A extends Record<Q['ask'], unknown>> {
  /** 取一個問題的答案：快取有就用快取，`fresh` 或未問過才真正送出。 */
  ask<T extends Q>(question: T, fresh?: boolean): Promise<A[T['ask']]>
  /** 主機回覆：以編號配對先前送出的問題，`failed` 表示沒有答到。 */
  receive(message: { id: number; failed?: boolean } & Partial<A>): void
  /** 給頁面用的 hook：答案未到先給 `null`，失敗另有標記，並可重試；
   *  問題一變就重新問。傳入 `refresh` 的頁面（內容會隨使用而變）：
   *  `refresh` 改變（頁面再顯示）或已有快取（頁面重開）時背景重問，
   *  期間先顯示快取的舊答案。 */
  useAsked<T extends Q>(
    question: T | null,
    refresh?: number,
  ): { answer: A[T['ask']] | null; failed: boolean; retry(): void }
  /** 清空全部快取（登入／登出後，舊帳戶的答案不能再用）。 */
  clear(): void
}

// 等主機回覆的上限：主機還要再向服務商查詢，給足 20 秒。
const WAIT_LIMIT_MS = 20_000

interface Pending {
  field: string
  settle(answer: unknown): void
  giveUp(): void
}

export function createAsking<Q extends { ask: string }, A extends Record<Q['ask'], unknown>>(
  send: (id: number, question: Q) => void,
  preview: (question: Q) => Promise<unknown>,
  inHost: () => boolean,
  /** 每個新答案到手時通知一聲（例如 Spotify 要留起部分答案下次用）。 */
  answered?: (question: Q, answer: unknown) => void,
): Asking<Q, A> {
  const cache = new Map<string, unknown>()
  const pending = new Map<number, Pending>()
  let sequence = 0

  // 向主機送一條問題，等對應編號的回覆；逾時就當沒有答到。
  function askHost(question: Q): Promise<unknown> {
    sequence += 1
    const id = sequence
    return new Promise<unknown>((resolve, reject) => {
      pending.set(id, { field: question.ask, settle: resolve, giveUp: reject })
      send(id, question)
      setTimeout(() => {
        if (pending.delete(id)) reject(new Error('not answered'))
      }, WAIT_LIMIT_MS)
    })
  }

  async function ask<T extends Q>(question: T, fresh = false): Promise<A[T['ask']]> {
    const key = JSON.stringify(question)
    const cached = cache.get(key)
    if (cached && !fresh) return cached as A[T['ask']]
    // 不在主機環境（例如預覽）就走預覽的假答案，流程其餘相同。
    const answer = await (inHost() ? askHost(question) : preview(question))
    cache.set(key, answer)
    answered?.(question, answer)
    return answer as A[T['ask']]
  }

  function receive(message: { id: number; failed?: boolean } & Partial<A>): void {
    const entry = pending.get(message.id)
    if (!entry) return
    pending.delete(message.id)
    const answer = message[entry.field as keyof A]
    if (message.failed || answer === undefined) entry.giveUp()
    else entry.settle(answer)
  }

  function useAsked<T extends Q>(
    question: T | null,
    refresh?: number,
  ): { answer: A[T['ask']] | null; failed: boolean; retry(): void } {
    // 以序列化後的問題作身份：內容相同即同一條問題。
    const key = question ? JSON.stringify(question) : ''
    const [attempt, setAttempt] = useState(0)
    const lastRefresh = useRef(refresh)
    const [shown, setShown] = useState<{ key: string; answer: A[T['ask']] | null; failed: boolean }>(() => ({
      key,
      answer: question ? ((cache.get(key) as A[T['ask']] | undefined) ?? null) : null,
      failed: false,
    }))

    useEffect(() => {
      if (!question) return
      let alive = true
      const cached = cache.get(key) as A[T['ask']] | undefined
      // 要重問的情況：頁面再顯示（refresh 變了），或重開已有快取的頁面。
      const refetch = refresh !== undefined && (lastRefresh.current !== refresh || cached !== undefined)
      lastRefresh.current = refresh
      if (refetch && cached !== undefined) setShown({ key, answer: cached, failed: false })
      ask(question, refetch).then(
        (answer) => {
          if (alive) setShown({ key, answer, failed: false })
        },
        () => {
          // 重問失敗時保留舊答案；從未答到才標記失敗。
          if (alive && cached === undefined) setShown({ key, answer: null, failed: true })
        },
      )
      return () => {
        alive = false
      }
      // key 已代表整條問題的內容。
      // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [key, attempt, refresh])

    // 顯示的狀態若屬於上一條問題，先當未有答案。
    const current = shown.key === key
    return {
      answer: current ? shown.answer : null,
      failed: current && shown.failed,
      retry() {
        setShown({ key, answer: null, failed: false })
        setAttempt((n) => n + 1)
      },
    }
  }

  return {
    ask,
    receive,
    useAsked,
    clear() {
      cache.clear()
    },
  }
}
