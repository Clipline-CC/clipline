param([switch]$Release)
$ErrorActionPreference = 'Stop'
Push-Location (Split-Path $PSScriptRoot -Parent)
try {
    # Both shells build clipline-app.exe. Keep the pipe server separate so
    # switching builds can never launch a Tauri window instead of a recorder.
    $options = @('build', '--locked', '--target-dir', 'target/electron',
        '-p', 'clipline-app', '-p', 'clipline-plugin-host',
        '--no-default-features', '--features', 'clipline-app/electron')
    if ($Release) { $options += '--release' }
    & cargo @options
    if ($LASTEXITCODE -ne 0) { throw 'Electron recorder build failed.' }
    if ($Release) {
        $version = (Get-Content apps/clipline-app/tauri.conf.json -Raw | ConvertFrom-Json).version
        & .\node_modules\.bin\electron-builder.cmd --win nsis --x64 --publish never "-c.extraMetadata.version=$version"
        if ($LASTEXITCODE -ne 0) { throw 'Electron installer build failed.' }
    }
} finally {
    Pop-Location
}
