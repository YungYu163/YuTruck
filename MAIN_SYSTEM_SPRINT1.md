# YestPlay main-system sprint 1 (GPL-3.0-or-later)

Based only on the GPL 2.4.1 tree already in this repository. No closed-source WestPlay code or assets were
viewed, copied or decompiled. `LICENSE` is included unchanged in the incremental package.

## Changes

1. **Reefer cannot show stale temperatures as live.** Status and command requests to Zasty's localhost API now
   time out after 1.5 seconds, polls never overlap, malformed replies are rejected instead of crashing on
   numeric formatting, and controls are disabled while a command is in flight (preventing an accidental
   double power toggle).
2. **Companion polling and page recovery.** A failed game-running check is handled instead of producing an
   unhandled rejection every two seconds. A page that recovers through the automatic retry and then renders
   stably for five seconds regains its automatic retry for a later, unrelated failure.
3. **Map progress uses less companion CPU.** The gliding map-progress repaint pauses while the companion
   window is hidden and settles exactly at its ceiling instead of issuing endless tiny updates. Host status
   still catches the display up when the window returns.

## Verification here (Linux)

- `npx tsc -b` passed.
- `npm test` passed: 76 test files, 527 tests (including 3 new Reefer status/timeout tests).
- `npm run lint`: 0 errors, 17 pre-existing warnings.
- No Rust files were changed in this sprint, and no Cargo/Rust toolchain is available in this Linux
  environment, so Rust was not compiled here.
- Windows/WebView2/ETS2 behaviour is **not** verified yet.

## Windows verification for Yu

1. Close ETS2, official WestPlay and YestPlay. Overlay this zip into `westplay-gpl`, preserving
   `node_modules`, `target`, settings, prepared maps and sign-ins.
2. In PowerShell in `westplay-gpl`, run `cargo build --release -p westplay-plugin`, then
   `cargo build --release -p westplay-maps`, then `npx tauri dev`.
3. In YestPlay Setup, choose Reinstall while ETS2 is closed and confirm the plugin is current.
4. Start ETS2 with Zasty running, enter the cab, open Reefer, and confirm live temperature plus power and
   setpoint controls. Tap power once only; buttons should briefly disable and the state should change once.
5. Stop/close Zasty (or pause its local service if available) while Reefer is open: within about two
   seconds it should show not connected rather than keeping the old temperature. Restart Zasty and confirm
   live values return without restarting YestPlay.
6. In the companion, switch repeatedly between Map, Accounts, Truck Screen and Setup for two minutes; no
   blank page or `STATUS_BREAKPOINT` should appear. If a map rebuild is already needed, minimise/hide the
   companion during it, restore it, and confirm progress catches up and the window remains responsive.
