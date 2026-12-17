# Stability and performance changes

This fork is based on the GPL-3.0-or-later WestPlay 2.4.1 source. The changes below were independently
implemented from public release-note behaviour and the GPL source already in this repository. No closed-source
WestPlay code or assets were viewed or copied. `LICENSE` is unchanged.

## Implemented

### 1. Map preparation leaves room for WestPlay and Windows

- A fast map build now uses all but one processor thread instead of every thread. Normal builds still use half
  the processor.
- Extra map blocks may only start past the usual budget while the PC has the existing four-fifths memory share
  plus additional headroom (one thirty-second of total memory, clamped to 256 MiB–1 GiB) still free.
- When the separate `westplay-maps.exe` builder is used, it starts at Windows below-normal priority. It can
  still use otherwise-idle cycles, but the companion, WebView and game win when they contend.
- The English “Prepare maps faster” explanation and the host log now say “all but one thread”. Other locales
  still carry their previous wording for that one detail.

Trade-off: a fast build may take slightly longer on a fully loaded PC. The aim is to stop the companion becoming
unresponsive or its WebView renderer failing while the map is being prepared.

### 2. Companion pages fail independently

- Each companion section is wrapped in a page error boundary.
- If a page throws while rendering, the section list and truck-screen preview stay up. The page retries once
  automatically after one second; after that, a manual “Try Again” button is shown with the error message.
- Switching sections mounts a fresh boundary.

Limit: a React error boundary cannot catch a native WebView renderer crash such as `STATUS_BREAKPOINT`. The
map-build resource changes above are intended to reduce the pressure behind that failure; they are not a proof
that it can never recur.

### 3. Optional 30 fps cab-screen publishing

- Companion → Truck Screen → Frame rate now offers 30 fps and 60 fps. Sixty remains the default, including for
  existing settings files and invalid stored values.
- The setting is stored as `screen.frameRate` (`fps30` / `fps60`) and applied live to the capture pipeline and
  to any pipeline rebuilt later.
- At 30 fps, cursor redraws follow the same rate, so the setting halves that publishing work too. At 60 fps,
  the established finer cursor interval is unchanged.
- A frame waiting when the rate changes is kept and published on the new schedule.
- No display-refresh option is offered: capture and map pacing would both need redesigning before rates above
  60 could be claimed honestly.

The new frame-rate and page-failure strings are translated for English, Traditional Chinese and Simplified
Chinese. Other locales currently contain the English text so every locale remains complete; they should be
translated before a public release.

## Verification done here

- UI dependencies installed with `npm ci --ignore-scripts`.
- `npx tsc -b` passed.
- `npm run lint` completed with pre-existing warnings; no lint errors.
- `npm test` passed: 74 test files, 523 tests. This includes updating the Home-order test to expect the
  existing Reefer app before Settings.
- Changed Rust files passed a tree-sitter Rust syntax parse.
- Rust was **not** compiled or unit-tested here: this Linux environment has no Cargo/Rust toolchain, and the
  host code targets Windows. New Rust unit tests were added for thread reservation, memory headroom, frame-rate
  settings fallback and capture schedule switching, but they still need a Windows run.
- The Reefer app code was not changed.

## Windows test steps

Run from the `westplay-gpl` folder, with ETS2 closed for the reinstall step:

```powershell
cargo build --release -p westplay-plugin
cargo build --release -p westplay-maps
cargo test -p westplay-mapdata threads
cargo test -p westplay-host settings::
cargo test -p westplay-host capture::
npm install
npx tauri dev
```

If a package name above is rejected, run `cargo test --workspace` and record the failing package instead of
skipping it.

Then verify:

1. In the companion, open Setup and choose Reinstall. Confirm the plugin is current.
2. Open Map, ensure “Prepare maps faster” is on, choose Prepare Maps Again, and while it builds repeatedly open
   Map and the other sections. The companion should remain responsive; note any `STATUS_BREAKPOINT`, freeze or
   page-failure panel, plus the map percentage when it happens.
3. Open Truck Screen and switch Frame rate between 60 fps and 30 fps. Start ETS2, enter the cab, and confirm
   the screen keeps updating after each switch; 30 fps may look less smooth but must not freeze or blank.
4. Return to 60 fps, open Home page 2, open Reefer, and confirm live temperature plus power and setpoint
   controls still work with Zasty running.
5. Restart the companion and confirm the chosen frame rate is still selected.
