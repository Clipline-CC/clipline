# Run each variant on its own fresh Windows runner, outside release-signing.
param([Parameter(Mandatory)][ValidateSet('regular', 'standalone')][string]$Variant)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$version = (Get-Content "$root/apps/clipline-app/tauri.conf.json" -Raw | ConvertFrom-Json).version
$suffix = if ($Variant -eq 'standalone') { '-standalone' } else { '' }
$installer = "$root/dist/Clipline_${version}_x64$suffix-setup.exe"
$destination = Join-Path $env:LOCALAPPDATA 'Clipline'
if (Test-Path -LiteralPath $destination) { throw 'Install verification requires a clean runner.' }
& "$PSScriptRoot/sign-authenticode.ps1" -VerifyOnly $installer
$process = Start-Process -FilePath $installer -ArgumentList '/S' -WindowStyle Hidden -Wait -PassThru
if ($process.ExitCode -ne 0) { throw "$Variant install failed with exit code $($process.ExitCode)." }
foreach ($name in 'clipline-app.exe', 'clipline-plugin-host.exe', 'uninstall.exe') {
    & "$PSScriptRoot/sign-authenticode.ps1" -VerifyOnly "$destination/$name"
}
