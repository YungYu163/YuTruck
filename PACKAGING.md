# YestPlay Windows packaging

YestPlay is an unofficial GPL-3.0-or-later fork of WestPlay 2.4.1 by
YUX2004. The installer includes the GPL `LICENSE`, third-party notices and
third-party licences. The upstream updater is disabled: YestPlay must never
replace itself with an official WestPlay build.

## Build the installer

On Windows, double-click `Build-YestPlay.bat`, or run from the repository
root:

```powershell
npm run build
```

The script builds, in order:

1. `westplay-plugin` (`westplay.dll`)
2. `westplay-maps` (`westplay-maps.exe`)
3. `westplay-probe` (`westplay-probe.exe`)
4. the release UI, including the native Reefer app
5. the Tauri NSIS installer using `app/tauri.release.conf.json`

Expected outputs:

- `target\release\bundle\nsis\YestPlay_2.4.1-yux2004.1_x64-setup.exe`
  (exact Tauri file name may vary slightly by CLI version)
- `dist\YestPlay-2.4.1-yux2004.1-setup.exe` (stable copy made by the script)

## Install and run

Run the setup executable, finish the current-user NSIS installation, then
open **YestPlay** from the Start menu or desktop shortcut. No shell, Node.js
or Rust is needed after installation. Microsoft Edge WebView2 Runtime is
required; the installer checks for a working runtime before installing.

Internal `westplay.*` file names and the `app.westplay` identifier are kept
for compatibility with existing settings, prepared maps, sign-ins and the
game plugin. They do not imply affiliation with or endorsement by the
original WestPlay author.
