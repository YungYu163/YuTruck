# YuTruck Windows packaging

YuTruck is a modified version of WestPlay 2.4.1 by enes-less, licensed
under GPL-3.0, with modifications by Yu (YUX2004). The installer includes
the GPL-3.0 `LICENSE`, the `NOTICE` file, third-party notices and
third-party licences. Updater artifacts
are disabled: YuTruck never updates itself automatically, it only notifies
the player when the official website publishes a newer version.

## Build the installer

On Windows, double-click `Build-YuTruck.bat`, or run from the repository
root:

```powershell
npm run build
```

The script builds, in order:

1. `yestplay-plugin` (`yestplay.dll`)
2. `yestplay-maps` (`yestplay-maps.exe`)
3. `yestplay-probe` (`yestplay-probe.exe`)
4. the release UI, including the native Reefer app
5. the Tauri NSIS installer using `app/tauri.release.conf.json`

Expected outputs:

- `target\release\bundle\nsis\YuTruck_2.6.2_x64-setup.exe`
  (exact Tauri file name may vary slightly by CLI version)
- `dist\YuTruck-2.6.2-setup.exe` (stable copy made by the script)

## Install and run

Run the setup executable, finish the current-user NSIS installation, then
open **YuTruck** from the Start menu or desktop shortcut. No shell, Node.js
or Rust is needed after installation. Microsoft Edge WebView2 Runtime is
required; the installer checks for a working runtime before installing.

All internal identifiers (crate names, the `app.yutruck` identifier (migrated from `app.yestplay` on first launch), URI
schemes, storage keys, the game plugin and mod file names) were renamed to
YuTruck. The first launch after the rename therefore starts with fresh
settings, prepared maps and sign-ins, and the old plugin and mod files are
removed automatically on the next install.

## Update notifications

The app periodically reads `version.json` from the official website and
prompts the player when a newer version is published. To enable it:

1. Publish `website/version.json` at the website root, keeping `version`
   equal to the released version and `url` pointing at the installer.
2. Set `UPDATE_VERSION_URL` in `app/src/main.rs` to the full https address
   of that file, then rebuild. Leaving it empty disables the check.
