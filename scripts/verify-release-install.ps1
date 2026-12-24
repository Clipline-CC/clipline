# Run each variant on its own fresh Windows runner, outside release-signing.
param([Parameter(Mandatory)][ValidateSet('regular', 'standalone', 'electron')][string]$Variant)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$version = (Get-Content "$root/apps/clipline-app/tauri.conf.json" -Raw | ConvertFrom-Json).version
$suffix = if ($Variant -eq 'regular') { '' } else { "-$Variant" }
$installer = "$root/dist/Clipline_${version}_x64$suffix-setup.exe"
$destination = Join-Path $env:LOCALAPPDATA 'Clipline'
$arguments = @('/S')
if ($Variant -eq 'electron') {
    $destination = Join-Path $env:RUNNER_TEMP 'Clipline Electron'
    # NSIS requires /D last and unquoted, even when the path contains spaces.
    $arguments += "/D=$destination"
}
if (Test-Path -LiteralPath $destination) { throw 'Install verification requires a clean runner.' }
& "$PSScriptRoot/sign-authenticode.ps1" -VerifyOnly $installer
$process = Start-Process -FilePath $installer -ArgumentList $arguments -WindowStyle Hidden -Wait -PassThru
if ($process.ExitCode -ne 0) { throw "$Variant install failed with exit code $($process.ExitCode)." }
if ($Variant -eq 'electron') {
    foreach ($name in 'Clipline Electron.exe', 'Uninstall Clipline Electron.exe', 'resources/app.asar',
             'resources/target/release/clipline-recorder.exe', 'resources/target/release/clipline-plugin-host.exe') {
        $file = Get-Item -LiteralPath "$destination/$name"
        if ($file.PSIsContainer -or !$file.Length) { throw "Missing Electron payload: $name" }
    }
    return
}
foreach ($name in 'clipline-app.exe', 'clipline-plugin-host.exe', 'uninstall.exe') {
    & "$PSScriptRoot/sign-authenticode.ps1" -VerifyOnly "$destination/$name"
}
