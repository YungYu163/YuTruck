# YestPlay cleanup group 1: low-risk deletions (baseline 2.5.0 commit 1083747)
# Run from the YestPlay repo root (the folder containing app\tauri.conf.json).
# Deletes only the 27 files listed below. Missing files are skipped, not errors.
$ErrorActionPreference = "Continue"
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
if (-not (Test-Path (Join-Path $root "app\tauri.conf.json"))) {
  Write-Host "ERROR: app\tauri.conf.json not found next to this script." -ForegroundColor Red
  Write-Host "Put this script in the YestPlay repo root and run it there."
  pause; exit 1
}
$keep = @(
  "app/icons/32x32.png",
  "app/icons/128x128.png",
  "app/icons/128x128@2x.png",
  "app/icons/icon.ico"
)
foreach ($k in $keep) {
  if (-not (Test-Path (Join-Path $root $k))) {
    Write-Host "ERROR: required icon missing: $k - aborting, nothing deleted." -ForegroundColor Red
    pause; exit 1
  }
}
$files = @(
  "assets/logo.svg",
  "assets/logo-flat.svg",
  "assets/logo-reference.png",
  "assets/tablet/Kedi739.pmg",
  "app/icons/source.png",
  "app/icons/icon.icns",
  "app/icons/64x64.png",
  "app/icons/Square30x30Logo.png",
  "app/icons/Square44x44Logo.png",
  "app/icons/Square71x71Logo.png",
  "app/icons/Square89x89Logo.png",
  "app/icons/Square107x107Logo.png",
  "app/icons/Square142x142Logo.png",
  "app/icons/Square150x150Logo.png",
  "app/icons/Square284x284Logo.png",
  "app/icons/Square310x310Logo.png",
  "app/icons/StoreLogo.png",
  "README-YestPlay-2.5.0.md",
  "MAIN_SYSTEM_SPRINT1.md",
  "MAIN_SYSTEM_SPRINT2.md",
  "MAIN_SYSTEM_SPRINT3.md",
  "MAP_SPEED_CHANGES.md",
  "REEFER_CHANGES.md",
  "STABILITY_CHANGES.md",
  "WEBVIEW_STABILITY_CHANGES.md",
  "WINDOW_CHROME_CHANGES.md",
  "YESTPLAY_CHANGES.md"
)
Write-Host "YestPlay cleanup group 1 - files to delete ($($files.Count)):"
foreach ($f in $files) {
  $p = Join-Path $root $f
  if (Test-Path $p) { Write-Host "  [exists]  $f" } else { Write-Host "  [missing] $f (will skip)" }
}
Write-Host ""
Write-Host "Kept icons (referenced by tauri.conf.json): $($keep -join ', ')"
$answer = Read-Host "Delete the existing files above? Type Y to continue"
if ($answer -ne "Y" -and $answer -ne "y") { Write-Host "Cancelled, nothing deleted."; pause; exit 0 }
$deleted = 0; $skipped = 0
foreach ($f in $files) {
  $p = Join-Path $root $f
  if (Test-Path $p) { Remove-Item -LiteralPath $p -Force; Write-Host "Deleted: $f"; $deleted++ }
  else { Write-Host "Skipped (not found): $f"; $skipped++ }
}
Write-Host ""
Write-Host "Done. Deleted $deleted, skipped $skipped."
Write-Host "Next: run npx tauri dev to confirm it opens, then check git status (expect about $deleted deleted files) before committing."
pause
