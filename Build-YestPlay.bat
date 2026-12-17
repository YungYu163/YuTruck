@echo off
setlocal
cd /d "%~dp0"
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
