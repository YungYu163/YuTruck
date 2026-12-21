/**
 * 視窗拖拽判定（第 7 批收尾，獨立重寫）。
 * 只有主按鈕（左鍵）在拖拽條上按下才移動視窗，
 * 且永不從按鈕、連結或輸入欄位開始拖拽。
 */
const INTERACTIVE = 'button, a, input, textarea, select, [contenteditable="true"]'

export function shouldStartWindowDrag(button: number, target: EventTarget | null): boolean {
  if (button !== 0) return false
  if (typeof Element === 'undefined' || !(target instanceof Element)) return true
  return target.closest(INTERACTIVE) === null
}
