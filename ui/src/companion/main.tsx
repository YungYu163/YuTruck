import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { Companion } from './Companion'
import { installDiagnosticCapture } from './diagnostics'

/**
 * Companion 入口（第 7 批收尾，獨立重寫）。
 * 診斷捕捉在渲染前安裝一次；右鍵選單只保留在輸入欄位
 * （複製貼上），其餘位置不出現瀏覽器選單。
 */
installDiagnosticCapture()

const EDITABLE = 'input, textarea, [contenteditable="true"]'
document.addEventListener('contextmenu', (event) => {
  const target = event.target instanceof Element ? event.target : null
  if (!target?.closest(EDITABLE)) event.preventDefault()
})

const root = document.getElementById('root')
if (!root) throw new Error('YestPlay companion root element is missing')

createRoot(root).render(
  <StrictMode>
    <Companion />
  </StrictMode>,
)
