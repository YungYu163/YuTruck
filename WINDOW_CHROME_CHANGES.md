# YestPlay companion window frame

YestPlay now draws its own companion frame inside a transparent, undecorated Tauri window. This is an
original cold-chain design; no closed-source WestPlay interface or assets were copied.

## What changed

- The outer Tauri window is 928x628: the established 900x600 companion shell plus a 14px transparent
  gutter on every side for the shell's soft shadow.
- The shell has 28px rounded corners, a fine ice-cyan edge and layered static shadows.
- A quiet amber/ice drag grip sits at the top. Dragging the top strip moves the window; the
  minimise and close controls are separate petrol-glass buttons at the top right.
- The section list is a floating rounded panel inside the shell. Its width and the page column's
  left edge are unchanged, so the 900x600 account/map layout does not move.
- The brand byline now sits under the YestPlay name instead of being clipped at the sidebar edge.
- Tauri permissions were added only for start-dragging, minimise and close.
- No backdrop blur or perpetual animation was added. The existing account/map renderer-stability
  safe mode remains in place.

## Verification

- `npx tsc -b` passed.
- `npm run lint` passed with 0 errors and 18 pre-existing warnings.
- `npm test` passed: 75 test files, 524 tests, including the new window-drag predicate test.
- Tauri JSON files parse successfully.

## Windows check still required

1. Fully close the official WestPlay, ETS2 and any running YestPlay dev process.
2. Overlay the changed files into the existing `westplay-gpl` folder; do not delete
   `node_modules`, `target`, settings or prepared maps.
3. Run `npx tauri dev`.
4. Confirm the native title bar is gone, the corners are transparent/rounded, and the soft shadow
   is visible without a square halo.
5. Drag from the top grip and top strip; minimise and restore from the taskbar; reopen and close
   with the custom close button.
6. Open Accounts and Map repeatedly and leave each open briefly. Confirm no
   `STATUS_BREAKPOINT`, clipped sidebar text or shifted 900x600 page layout.
7. Start ETS2 and Zasty and confirm the Reefer app still shows live temperature and controls.
