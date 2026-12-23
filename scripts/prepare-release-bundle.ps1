# Run before Azure login. Only consume data from the build artifact, never its scripts.
param(
    [Parameter(Mandatory)][ValidateSet('nightly', 'stable')][string]$Channel
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = Split-Path $PSScriptRoot -Parent
$app = Join-Path $root 'apps/clipline-app'
$inputs = Join-Path $root 'unsigned'
& "$PSScriptRoot/prepare-nightly-assets.ps1" -Channel $Channel -ValidateOnly `
    -Tag $env:GITHUB_REF_NAME -Commit $env:GITHUB_SHA

$version = (Get-Content "$app/tauri.conf.json" -Raw | ConvertFrom-Json).version
$wv2 = Get-Content "$app/webview2-fixed-runtime.json" -Raw | ConvertFrom-Json
$files = @('regular.exe', 'standalone.exe', 'electron-setup.exe', 'worker.exe', 'notes.md', $wv2.archive_name)
$entries = @(Get-ChildItem -LiteralPath $inputs -Force)
if (Compare-Object ($files + 'ffmpeg') @($entries.Name) -CaseSensitive) {
    throw 'Unexpected unsigned bundle inputs.'
}
foreach ($entry in $entries) {
    if ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Linked input $entry" }
    if ($entry.Name -eq 'ffmpeg') {
        if (!$entry.PSIsContainer) { throw 'Missing FFmpeg directory.' }
    } elseif ($entry.PSIsContainer -or !$entry.Length) {
        throw "Expected a nonempty file for $entry"
    }
}
& "$PSScriptRoot/stage-webview2-runtime.ps1" -ArchivePath "$inputs/$($wv2.archive_name)"
& "$PSScriptRoot/verify-webview2-runtime.ps1" -RequirePayload
& "$PSScriptRoot/verify-ffmpeg-resource.ps1" -ResourceDirectory "$inputs/ffmpeg"
# Keep the notice from the tagged checkout.
Get-ChildItem "$inputs/ffmpeg" -Exclude README.md | Copy-Item -Destination "$app/ffmpeg/"

New-Item -ItemType Directory -Force -Path "$root/target/release", "$app/bin" | Out-Null
New-Item -ItemType Directory -Path "$root/dist" | Out-Null
$hook = (Join-Path $PSScriptRoot 'sign-bundle-file.ps1').Replace('\', '/')
@{ bundle = @{
    createUpdaterArtifacts = $false
    useLocalToolsDir = $true
    windows = @{ signCommand = @{
        cmd = 'pwsh'
        args = @('-NoProfile', '-File', $hook, '%1')
    } }
} } | ConvertTo-Json -Depth 6 | Set-Content "$app/tauri.signed.conf.json" -Encoding utf8NoBOM
"RELEASE_VERSION=$version" >> $env:GITHUB_ENV
