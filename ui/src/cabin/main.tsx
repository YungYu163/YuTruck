import '@fontsource-variable/instrument-sans'
import '@fontsource-variable/inter'
// YouTube 應用的字體，與 YouTube 本身一致。
import '@fontsource-variable/roboto'
import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { CabinApp } from './CabinApp'
import { installDemo } from './demo'
import { Recovery } from './shell/Recovery'
import { useCabin, useLive } from './state/store'
import './shell/shell.css'
import './shell/liquidGlass.css'
import './shell/apple.css'

/** 開發版把 store 暴露出來，方便在主控台除錯與瀏覽器預覽（`westplay.cabin`）。 */
function exposeStoresForDevelopment() {
  if (import.meta.env.DEV) {
    Object.assign(window, { westplay: { cabin: useCabin, live: useLive } })
  }
}

/** 把駕駛室掛載到頁面根節點；外層的 Recovery 負責畫面出錯後自動重試。 */
function mountCabin() {
  createRoot(document.getElementById('root')!).render(
    <StrictMode>
      <Recovery>
        <CabinApp />
      </Recovery>
    </StrictMode>,
  )
}

exposeStoresForDevelopment()
installDemo()
mountCabin()
