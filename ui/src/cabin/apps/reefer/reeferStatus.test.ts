import { describe, expect, it, vi } from 'vitest'
import { fetchWithTimeout, nextPollDelay, parseReeferStatus } from './reeferStatus'

describe('reefer status', () => {
  it('accepts a complete status', () => {
    expect(
      parseReeferStatus({ reefer: { box: 2.5, setpoint: 2, ambient: 21, cargo: '魚', state: 'low' } }),
    ).toMatchObject({ box: 2.5, cargo: '魚', alarm: false })
  })

  it('rejects malformed numbers instead of crashing on toFixed', () => {
    expect(parseReeferStatus({ reefer: { box: '2.5', setpoint: 2, ambient: 21, state: 'low' } })).toBeNull()
    expect(parseReeferStatus(null)).toBeNull()
  })

  it('aborts a hung localhost request', async () => {
    vi.useFakeTimers()
    const fetcher = vi.fn(
      (_input: string, init?: RequestInit) =>
        new Promise<Response>((_resolve, reject) => {
          init?.signal?.addEventListener('abort', () => reject(new DOMException('aborted', 'AbortError')))
        }),
    ) as unknown as typeof fetch
    const pending = fetchWithTimeout('http://localhost/status', 1500, fetcher)
    const assertion = expect(pending).rejects.toThrow('aborted')
    await vi.advanceTimersByTimeAsync(1500)
    await assertion
    vi.useRealTimers()
  })
})

describe('reefer poll backoff', () => {
  it('polls live every two seconds and backs off offline, recovering within ten seconds', () => {
    expect(nextPollDelay(true, 0)).toBe(2000)
    expect(nextPollDelay(false, 1)).toBe(2000)
    expect(nextPollDelay(false, 2)).toBe(4000)
    expect(nextPollDelay(false, 3)).toBe(8000)
    expect(nextPollDelay(false, 99)).toBe(8000)
    // Even a poll hanging to its 1.5 s timeout plus the longest delay stays under ten seconds.
    expect(nextPollDelay(false, 99) + 1500).toBeLessThan(10_000)
  })
})
