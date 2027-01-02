param([Parameter(Mandatory)][ValidateSet('regular', 'standalone')][string]$Variant)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = Split-Path $PSScriptRoot -Parent
$app = Join-Path $root 'apps/clipline-app'
$release = Join-Path $root 'target/release'
$worker = "$app/bin/clipline-plugin-host-x86_64-pc-windows-msvc.exe"
# Always start from this variant's original link output and a fresh sidecar.
Copy-Item -LiteralPath "$root/unsigned/$Variant.exe" -Destination "$release/clipline-app.exe" -Force
Copy-Item -LiteralPath "$root/unsigned/worker.exe" -Destination $worker -Force
$configs = @('--config', 'tauri.plugin-host.conf.json')
$suffix = ''
if ($Variant -eq 'standalone') {
    $configs += @('--config', 'tauri.standalone.conf.json')
    $suffix = '-standalone'
    if ($env:RELEASE_CHANNEL -eq 'nightly') {
        # Nearly 1 GB of runtime takes LZMA over ten minutes. bzip2 needs about
        # two and makes the installer a quarter larger. Stable keeps LZMA.
        $configs += @('--config', 'tauri.bzip2.conf.json')
    }
}
$configs += @('--config', 'tauri.signed.conf.json')
$env:CLIPLINE_BUNDLE_VARIANT = $Variant
# Use a fresh, job-local NSIS distribution for each variant.
if (Test-Path "$root/target/.tauri") { throw 'Expected an empty Tauri tool cache.' }
Push-Location $app
try {
    & $env:RELEASE_SIGNER bundle @configs
    if ($LASTEXITCODE -ne 0) { throw "Tauri bundle failed for $Variant." }
} finally {
    Pop-Location
}
Rename-Item -LiteralPath "$root/target/.tauri" -NewName "$variant-tools"
$base = "Clipline_$($env:RELEASE_VERSION)_x64"
Move-Item -LiteralPath "$release/bundle/nsis/$base-setup.exe" -Destination "$root/dist/$base$suffix-setup.exe"
