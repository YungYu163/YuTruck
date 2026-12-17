# YestPlay main-system sprint 3 (GPL-3.0-or-later)

Independent review of sprint 1 + sprint 2 before Yu's one test, fixing real defects found in the new
logic. This package (`yestplay-main-system-onetest-v2.zip`) is sprint 1 + sprint 2 + sprint 3 together;
test this one instead of the earlier onetest zip. Based only on the GPL 2.4.1 tree; no closed-source
WestPlay code or assets were viewed, copied or decompiled. `LICENSE` is included unchanged. No Rust
files were changed.

## Defects found and fixed

1. **Reefer poll loop could double up (high).** The cabin runs under React StrictMode in development
   (`npx tauri dev`, Yu's test route), which mounts effects twice; the old `alive` flag was set back to
   true by the second mount, so the first mount's poll loop kept running beside the new one. Polling
   is now generation-scoped, so a previous mount's loop dies. Also: two taps in the same frame could
   both pass the state-only busy check and toggle power twice (now ref-guarded); an HTTP error from a
   command counted as success (now marks offline at once, as sprint 2 claimed); a refresh requested
   while a poll was in flight was dropped (now queued); and the offline backoff capped at 10 s plus a
   1.5 s timeout could delay noticing Zasty's return past ten seconds (now capped at 8 s).
2. **Diagnostics redaction leaked account names (high, privacy).** `\\server\Users\<name>\...` (the
   share is Users itself), `\\?\UNC\server\share\Users\<name>\...`, `//server/share/Users/<name>/...`,
   `\Users\<name>\...`, relative `Users\<name>\...`, drive-relative `C:Users\<name>\...` and
   `D:\Games\Users\<name>\...` all passed through with the name intact. All are now redacted,
   including the server/share names; ordinary prose mentioning "Users" is untouched.
3. **Failed map/places/time-zone loads did not retry on the host's word (medium).** Sprint 2 stopped
   caching failures, but the hooks kept showing the failed result until a remount, and the time-zone
   follower returned early for the same map even when its grid had failed. All three now retry when
   the host names the map again. The sea-tile list fetch also had no timeout and its failure lost the
   whole map; it now times out at 10 s and the map degrades to plain tiles.
4. **Half-written map manifests could crash screens (medium).** Validation only checked zooms, bounds
   and centre; a non-list `labels`, a zero/NaN `scale`, non-string file names or a malformed `world`
   were trusted. Optional fields are now shape-checked, bounds/centre range-checked, and label/place
   entries filtered to the shape the code reads (an unknown place kind crashed search).
5. **Nonsense numbers could still reach the cab (medium).** A negative or NaN deadline printed an
   "undefined" weekday; NaN route time projected lateness/arrival; NaN cargo mass and planned
   distance printed "NaN t"/"NaN km"; the ETA pill showed `00:00 arrival · 0 min · 0 m` on NaN
   telemetry instead of hiding; overspeed could stick red on NaN. All guarded.
6. **Map ETA froze during a stall (low).** Samples only arrive when progress moves, so a stalled
   build kept promising the same ETA indefinitely. The estimate now expires after 30 s without
   movement, and `etaLabel` rejects NaN/negative seconds.
7. **Gliding progress could run backwards or NaN (low).** A builder word past its stage's end made
   the ceiling lower than the word, dragging shown progress down every tick; a NaN word made the bar
   and percent NaN. Progress is clamped and the ceiling never sits behind the word.
8. **Settings load gave up too easily; event subscriptions gave up for good (low).** The initial
   settings load retried once after 1 s, easy for a slow host start to outlast; it now retries with
   backoff. Companion event subscriptions stopped retrying after five attempts, freezing host
   status/settings for the whole run; they now retry with capped backoff while wanted.
9. **Fork version guard edges (low).** A fork candidate counted as an "update" over an upstream
   install, and components past Number's exact range compared equal. Both sides must now be fork
   builds, and components compare as digit strings.

Reviewed without finding a substantive defect: settings save queue ordering/rollback, host freshness
watchdog, host message isolation, TruckersMP/building/raised-road fetch timeouts and index retry,
companion setup timeout and page-boundary recovery, About report download fallback, `format.ts`
invalid-value handling, destination cross-day/deadline logic.

## Verification here (Linux)

- `npx tsc -b` passed.
- `npm test`: 83 test files, 559 tests, all passed (sprint 2 was 82 files / 543 tests; 16 new tests
  cover the fixes above).
- `npm run lint`: 0 errors, 17 pre-existing warnings (none new).
- No Rust files changed; no Cargo in this environment, so Rust was not compiled here.
  Windows/WebView2/ETS2 behaviour is **not** verified yet — that is Yu's one test below.

## Yu's one Windows test

Same list as sprint 2 (`MAIN_SYSTEM_SPRINT2.md`), with the zip swapped: overlay
`yestplay-main-system-onetest-v2.zip` instead of the earlier onetest zip. No new test items are
added; two existing items now have sharper expectations:

- Item 3 (About report): the pasted report must contain no Windows account name in any path form.
- Item 6 (Reefer): after restarting Zasty, live values return within ten seconds; tapping power
  rapidly still toggles only once.
