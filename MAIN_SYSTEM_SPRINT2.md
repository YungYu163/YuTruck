# YestPlay main-system sprint 2 (GPL-3.0-or-later)

One-test package: sprint 1 + sprint 2 together, so Yu tests once. Based only on the GPL 2.4.1 tree;
no closed-source WestPlay code or assets were viewed, copied or decompiled. `LICENSE` is included
unchanged. New gameplay features were deliberately deferred; this round is the main system only.

## Sprint 1 (included)

Reefer stale-temperature protection (1.5 s timeouts, no overlapping polls, malformed replies rejected,
controls disabled in flight); companion polling/page-recovery fixes; map-progress repaint pauses while
hidden. See `MAIN_SYSTEM_SPRINT1.md`.

## Sprint 2 changes

1. **Diagnostics that are safe to share.** About's report now includes generation time, host-status age,
   truck/elevated state, settings summary (frame rate, map options, language), per-profile map states,
   map build time and recent companion errors. Windows account/home paths are redacted (including spaced
   names, forward slashes and UNC paths); sign-in state is never included. If clipboard access is
   refused, the same report downloads as `yestplay-diagnostics-<time>.txt` instead of being lost.
   Unhandled companion errors and page failures are recorded (bounded, de-duplicated) for the report.
2. **Host watchdog.** If host status stops arriving for over 10 s (15 s at startup), the sidebar says
   主機無回應 with the age instead of claiming live; it recovers automatically. Startup setup loading
   times out after 15 s into a retry button instead of loading forever.
3. **Settings cannot be silently lost or reordered.** Saves run serially; stale responses and the
   initial load cannot overwrite newer optimistic/event values; load retries once; save failures roll
   back safely and are shown globally in the companion, not only on some pages.
4. **Map preparation ETA.** The Map page banner shows an estimated time left once progress has moved
   enough to estimate honestly (raw builder progress, only while actually building; waiting time and
   display animation do not distort it; restarts reset it).
5. **Map data recovery.** A failed map manifest/places/time-zone load is no longer cached forever —
   the next mount or host word retries. Manifests are validated before use, and fetches time out
   instead of hanging.
6. **Bigger driving numbers.** Speed-limit sign 66→80 px, live speed 74→88 px (36 px figures), ETA pill
   larger; short screens scale up too (56/62 px). Invalid telemetry (NaN/infinity/negative) can no
   longer format into nonsense in speed, distance, clock or gear.
7. **Reefer polling backoff.** Live every 2 s; offline backs off to 10 s so a closed Zasty is not
   hammered, recovery still noticed within 10 s. A failed command marks it offline immediately.
8. **Host message isolation.** One malformed cabin host message cannot break dispatch of the rest.
9. **Route warnings.** Projected lateness warns before the deadline ("Late 25 min") while there is
   still time to hurry; arrival times name the weekday when they fall on another day; overspeed red
   has hysteresis so it does not flicker at the limit boundary; onboarding's map step shows the same
   progress and ETA as the Map page.
10. **Layer/feed recovery.** 3D building and raised-road indexes retry with backoff and all their
    fetches time out; TruckersMP feed fetches time out so stale players clear; companion event
    subscriptions retry with backoff; game-running/demo polling cannot overlap.
11. **Fork update guard.** Version comparison only accepts exact `x.y.z-yux2004.n` fork builds; upstream
   WestPlay versions are never treated as updates. (No update feed is configured yet; the upstream
   updater remains disabled.)

Not done here, deliberately: Rust settings-write transaction locking (needs Windows build/test, not a
blind Linux edit) and any public release or author contact.

## Verification here (Linux)

- `npx tsc -b` passed.
- `npm test`: 82 test files, 543 tests, all passed (sprint 1 was 76 files / 527 tests).
- `npm run lint`: 0 errors, 17 pre-existing warnings (none new).
- No Rust files changed; no Cargo in this environment. Windows/WebView2/ETS2 behaviour is **not**
  verified yet — that is Yu's one test below.

## Yu's one Windows test

1. Close ETS2, official WestPlay and YestPlay. Overlay this zip into `westplay-gpl`, preserving
   `node_modules`, `target`, settings, prepared maps and sign-ins.
2. PowerShell in `westplay-gpl`: `cargo build --release -p westplay-plugin`, then
   `cargo build --release -p westplay-maps`, then `npx tauri dev`. In Setup choose Reinstall while
   ETS2 is closed; confirm the plugin is current.
3. Companion: switch Map/Accounts/Truck Screen/Setup/About repeatedly for two minutes — no blank page
   or `STATUS_BREAKPOINT`. In About, press 複製報告 and paste somewhere: check it has no Windows
   account name, and includes settings/map/recent-error lines.
4. Toggle several settings quickly (frame rate 30/60, map fast/buildings/roads), close and reopen
   YestPlay: the last choices must persist.
5. If a map rebuild is needed, watch the Map page: after ~10 s of building the banner should show an
   ETA (`~2 min`); minimise/restore during it and confirm progress catches up.
6. ETS2 + Zasty in the cab: Reefer live temperature, power once (buttons briefly disable, one toggle),
   setpoint up/down. Stop Zasty: not-connected within ~2 s; restart it: live values return within
   ~10 s without restarting YestPlay.
7. Drive with a route: speed-limit sign and live speed noticeably larger, ETA pill readable, overspeed
   turns red. Dashboard and Maps app both.
8. Report back: anything blank, stuck, wrong-sized, or a setting that did not persist — with the About
   report pasted if something failed.
