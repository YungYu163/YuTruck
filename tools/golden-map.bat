@echo off
rem YestPlay golden map comparison (stage 0 safety net).
rem Usage: golden-map.bat snapshot <built-map-folder> <golden.json> [--label name]
rem        golden-map.bat compare  <built-map-folder> <golden.json>
rem        golden-map.bat diff     <map-folder-a> <map-folder-b>
rem        golden-map.bat selftest
setlocal
cd /d "%~dp0.."
cargo run --release -p westplay-mapdata --example golden_map -- %*
exit /b %ERRORLEVEL%
