# YestPlay companion WebView stability fix

## Problem

Opening the companion's Accounts or Map page could replace the whole companion window with
WebView2's native `STATUS_BREAKPOINT` error page, even with the official WestPlay companion closed.
This is a renderer-process failure, so React error boundaries cannot catch it.

Both pages previously drove the decorative 1280x720 cabin preview iframe into heavy cabin apps:

- Accounts opened YouTube by default and switched to Spotify or Apple Music on hover.
- Map opened the full MapLibre/WebGL Maps app and repeatedly zoomed it in and out.

That preview also sits inside a 3D-transformed slab with liquid-glass filters, large backdrop
blurs, a reflected bezel, a perpetual float animation and pointer-driven tilt updates.

## Changes

- Accounts preview stays on Home; service glow and sign-in banners still change.
- Map preview stays on Home; map progress, settings and profile rows remain functional, and the
  automatic map zoom tour is removed.
- Companion cards, sidebar, sheets, veil and preview banner no longer use backdrop blur; their
  backgrounds are nearly opaque instead.
- The preview slab no longer floats, reflects or blurs its room light in the companion window.
- Pointer tilt updates are coalesced to one animation frame and quantized.
- Only the Tauri companion window uses WebView2 safe-mode browser arguments:
  `--disable-gpu --enable-low-end-device-mode`, plus disabled BackForwardCache. Wry's default
  disabled WebView2 features and redirection-bitmap feature are restated because setting
  `additionalBrowserArgs` replaces wry's defaults.
- The companion uses a fresh `yestplay-companion-safe` WebView data directory. This isolates it
  from a possibly damaged/shared profile and matches the changed browser arguments. It resets
  only companion WebView local storage/cache (including demo-preview state); host settings,
  prepared maps, game plugin installation and service sign-in profiles are stored elsewhere.

The in-game cabin host WebViews do not use the companion window's browser arguments, and the
Reefer app was not modified.

## Verification done here

- `npx tsc -b` passed.
- `npm run lint` completed with 0 errors and 18 pre-existing warnings.
- `npm test` passed: 74 test files, 523 tests.
- `app/tauri.conf.json` parses as JSON and changed UI files pass Prettier.

Windows/WebView2 behaviour still needs real-machine verification.

## Windows test steps

1. Fully close official WestPlay (including its tray icon), ETS2 and the current YestPlay dev
   process (`Ctrl+C` in its PowerShell window).
2. Overlay the updated files into the existing `westplay-gpl` folder. Do not delete
   `node_modules`, `target`, settings or prepared maps.
3. From `westplay-gpl`, run:

   ```powershell
   cargo build --release -p westplay-plugin
   cargo build --release -p westplay-maps
   npx tauri dev
   ```

4. In YestPlay, open Accounts and hover/click YouTube, Spotify and Apple Music rows. The right
   preview should stay on Home while its glow/banner changes; no `STATUS_BREAKPOINT` page should
   appear.
5. Open Map, leave it open for at least two minutes, switch repeatedly between Accounts, Map,
   Truck Screen and Setup, and move the mouse around the window. The preview should stay on Home
   on the Map page and the companion should remain responsive.
6. If a map rebuild is already needed, start it from Map and repeat the page switching while it
   prepares. Do not start an unnecessary rebuild solely for this test.
7. Open Setup and choose Reinstall while ETS2 is closed; confirm the plugin is current.
8. Start ETS2 with Zasty running, enter the cab, open Home page 2 and Reefer, and confirm live
   temperature plus power/setpoint controls still work.
9. If `STATUS_BREAKPOINT` still occurs, record which page/action triggered it, whether ETS2 or a
   map build was running, and capture the last PowerShell lines plus the YestPlay log. Do not keep
   clicking Reload repeatedly.
