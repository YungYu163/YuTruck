/**
 * Whether a pointer press on YestPlay's own title strip should move the companion window.
 * Only the primary button starts a drag, and never from the minimise/close controls themselves.
 */
export function shouldStartWindowDrag(button: number, target: EventTarget | null): boolean {
  if (button !== 0) return false
  return !(
    typeof Element !== 'undefined' &&
    target instanceof Element &&
    target.closest('button, a, input, textarea, select, [contenteditable="true"]')
  )
}
