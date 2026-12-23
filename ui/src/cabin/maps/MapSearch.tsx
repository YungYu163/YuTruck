import { useEffect, useState } from 'react'
import { create } from 'zustand'
import { SearchGlyph } from '../keyboard/glyphs'
import { useKeyboard } from '../keyboard/store'
import { TextField } from '../keyboard/TextField'
import { useText } from '../state/text'
import { Destinations } from './Destinations'

/** How long the word that the game took a change stays over the map, ms. */
const CONFIRMATION_MS = 2500
/** Must match the panel's closing animation in maps.css: how long it takes to shrink back, ms. */
const CLOSING_MS = 280
const FIELD = 'map-search'

/**
 * 搜尋面板的開關：入口已併入左側欄（Sidebar.tsx 的放大鏡圖標，
 * Yu 2026-12-23 拍板），地圖上不再浮搜尋標。左欄按下時先開地圖
 * 應用再置 open，面板在地圖頁掛載後即開啟。
 */
export const useMapSearchPanel = create<{ open: boolean; setOpen(open: boolean): void }>()((set) => ({
  open: false,
  setOpen: (open) => set({ open }),
}))

/**
 * Maps' search, opened from the sidebar's search icon (Yu 2026-12-23: no floating search button over the
 * map). It opens Destinations (Destinations.tsx) under the search field on the map's left, beside the
 * sidebar. The keyboard comes up when the field is pressed, not with the panel (owner 2026-11-03).
 * A change the game takes closes it, with a word over the map.
 */
export function MapSearch() {
  const text = useText()
  const [phase, setPhase] = useState<'closed' | 'open' | 'closing'>('closed')
  const [query, setQuery] = useState('')
  const [confirmation, setConfirmation] = useState<{ text: string; id: number } | null>(null)
  const typing = useKeyboard((state) => state.field?.id === FIELD)
  const requested = useMapSearchPanel((state) => state.open)

  useEffect(() => {
    if (!confirmation) return
    const timer = setTimeout(() => setConfirmation(null), CONFIRMATION_MS)
    return () => clearTimeout(timer)
  }, [confirmation])

  useEffect(() => {
    if (requested && phase === 'closed') setPhase('open')
  }, [requested, phase])

  // 離開地圖頁（面板卸載）時重置開關，免得回來時面板自行彈出。
  useEffect(() => () => useMapSearchPanel.getState().setOpen(false), [])

  useEffect(() => {
    if (phase !== 'closing') return
    const timer = setTimeout(() => {
      setPhase('closed')
      setQuery('')
    }, CLOSING_MS)
    return () => clearTimeout(timer)
  }, [phase])

  const close = () => {
    useKeyboard.getState().detach(FIELD)
    useMapSearchPanel.getState().setOpen(false)
    setPhase('closing')
  }

  return (
    <>
      {phase !== 'closed' ? (
        <div className={`map-search glass${typing ? ' typing' : ''}${phase === 'closing' ? ' closing' : ''}`}>
          <div className="map-search-top">
            <TextField
              id={FIELD}
              value={query}
              onChange={setQuery}
              returnKind="search"
              hint={text.searchPlaces}
              label={text.search}
              icon={<SearchGlyph />}
            />
            <button type="button" className="map-search-close" aria-label={text.close} onClick={close}>
              <svg viewBox="0 0 24 24" aria-hidden="true">
                <path d="m7 7 10 10M17 7 7 17" />
              </svg>
            </button>
          </div>
          <div className="destinations">
            <Destinations
              query={query}
              field={FIELD}
              onDone={(message) => {
                close()
                setConfirmation({ text: message, id: Date.now() })
              }}
            />
          </div>
        </div>
      ) : null}
      {confirmation && (
        <div key={confirmation.id} className="map-confirmation glass" role="status">
          {/* In a part of its own: what's on a glass comes and goes with it (liquidGlass.css). */}
          <span>{confirmation.text}</span>
        </div>
      )}
    </>
  )
}
