@echo off
setlocal
title YestPlay Build
cd /d "%~dp0"

rem YestPlay release build (2.6.0 and later).
rem -Awarnings silences rustc warnings (dead code, naming style) so the
rem build log stays readable. Compile errors still stop the build.
rem The dead code itself remains in the source; this only hides the noise.
if defined RUSTFLAGS (
  set "RUSTFLAGS=%RUSTFLAGS% -Awarnings"
) else (
  set "RUSTFLAGS=-Awarnings"
)

rem Remove pre-rename artifacts so an old yestplay file can never be
rem picked up by the installer bundling step by mistake.
for %%F in (
  "target\release\yestplay.dll"
  "target\release\yestplay-maps.exe"
  "target\release\yestplay-probe.exe"
) do if exist %%F del /q %%F
if exist "dist\yestplay*.exe" del /q "dist\yestplay*.exe"

if not exist "%~dp0tools\build-windows.ps1" (
  echo Missing tools\build-windows.ps1 - run this file from the YestPlay root folder.
  pause
  exit /b 1
)

powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0tools\build-windows.ps1"
set "RESULT=%ERRORLEVEL%"
echo.
if "%RESULT%"=="0" (
  echo Build finished. Installer is in the dist folder.
) else (
  echo Build failed with exit code %RESULT%.
)
pause
exit /b %RESULT%
