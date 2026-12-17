# YestPlay Windows installer build.
# Builds every native resource first, then the UI, then the Tauri NSIS installer.
# Internal westplay.* file names are retained for compatibility with existing
# settings, prepared maps, sign-ins and the installed game plugin.

$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot
Set-Location $Root

function Invoke-Step {
    param(
        [Parameter(Mandatory = $true)][string]$Name,
        [Parameter(Mandatory = $true)][scriptblock]$Command
    )
    Write-Host "`n=== $Name ===" -ForegroundColor Cyan
    & $Command
    if ($LASTEXITCODE -ne 0) {
        throw "$Name failed with exit code $LASTEXITCODE"
    }
}

foreach ($tool in @('cargo', 'node', 'npm.cmd')) {
    if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) {
        throw "Required tool not found on PATH: $tool"
    }
}

if (-not (Test-Path 'node_modules\@tauri-apps\cli') -or -not (Test-Path 'ui\node_modules')) {
    Invoke-Step 'Install npm dependencies' { npm.cmd install }
}

# The installer resources are read from target\release, so these must exist
# before Tauri starts bundling. westplay-probe.exe is installed beside the
# game plugin and is therefore part of the release, not an optional extra.
Invoke-Step 'Build game plugin' { cargo build --release -p westplay-plugin }
Invoke-Step 'Build map builder' { cargo build --release -p westplay-maps }
Invoke-Step 'Build plugin probe' { cargo build --release -p westplay-probe }

$required = @(
    'target\release\westplay.dll',
    'target\release\westplay-maps.exe',
    'target\release\westplay-probe.exe',
    'LICENSE',
    'THIRD_PARTY_NOTICES.md',
    'THIRD_PARTY_LICENSES.md',
    'app\icons\icon.ico'
)
foreach ($file in $required) {
    if (-not (Test-Path $file)) { throw "Missing release resource: $file" }
}

Invoke-Step 'Build release UI (including Reefer app)' {
    npm.cmd --prefix ui run build:release
}
if (-not (Test-Path 'ui\dist\cabin.html')) {
    throw 'UI build did not produce ui\dist\cabin.html'
}

# tauri.release.conf.json enables NSIS, bundles the native resources and
# licences, and keeps updater artifacts disabled for this unofficial fork.
Invoke-Step 'Build YestPlay NSIS installer' {
    npx.cmd tauri build --config app/tauri.release.conf.json --bundles nsis
}

$bundleDir = Join-Path $Root 'target\release\bundle\nsis'
$installer = Get-ChildItem $bundleDir -Filter '*.exe' -ErrorAction Stop |
    Sort-Object LastWriteTime -Descending |
    Select-Object -First 1
if (-not $installer) { throw "No NSIS installer found in $bundleDir" }

$dist = Join-Path $Root 'dist'
New-Item -ItemType Directory -Force $dist | Out-Null
$version = (Get-Content 'app\tauri.conf.json' -Raw | ConvertFrom-Json).version
$copy = Join-Path $dist "YestPlay-$version-setup.exe"
Copy-Item $installer.FullName $copy -Force

Write-Host "`nYestPlay installer ready:" -ForegroundColor Green
Write-Host $copy
Write-Host "Original Tauri output: $($installer.FullName)"
