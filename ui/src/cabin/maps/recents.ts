import { create } from 'zustand'
import { createJSONStorage, persist } from 'zustand/middleware'
import type { Destination } from './places'

// 最近到訪地點的記錄：只留最新數個，並持久化在本機。

/** 最多記住多少個地點。 */
const RECENT_LIMIT = 6

interface RecentsState {
  /** 最近選過的地點，最新排最前。 */
  places: Destination[]
  remember(place: Destination): void
}

/** 檢查一筆還原的資料是否仍像一個地點，藉此擋下舊版本或被改過的內容。 */
function looksLikeDestination(value: unknown): value is Destination {
  if (typeof value !== 'object' || value === null) return false
  const candidate = value as Record<string, unknown>
  return (
    typeof candidate.kind === 'string' &&
    typeof candidate.node === 'string' &&
    Array.isArray(candidate.at) &&
    candidate.at.length === 2
  )
}

/** 從持久化資料中挑出有效的地點，並截到上限之內。 */
function restorePlaces(stored: unknown): Destination[] {
  if (!Array.isArray(stored)) return []
  return stored.filter(looksLikeDestination).slice(0, RECENT_LIMIT)
}

/**
 * 玩家最近在目的地清單中選過的地點。
 * 再次選同一個地點會把它移到最前，不會重複出現。
 */
export const useRecents = create<RecentsState>()(
  persist(
    (set) => ({
      places: [],
      remember: (place) =>
        set((state) => {
          const others = state.places.filter((existing) => existing.node !== place.node)
          return { places: [place, ...others].slice(0, RECENT_LIMIT) }
        }),
    }),
    {
      name: 'westplay.recents',
      version: 1,
      storage: createJSONStorage(() => localStorage),
      partialize: (state) => ({ places: state.places }),
      merge: (stored, current) => ({
        ...current,
        places: restorePlaces((stored as { places?: unknown } | null)?.places),
      }),
    },
  ),
)
