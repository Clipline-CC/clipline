param(
    [Parameter(Mandatory)][ValidateSet('nightly', 'stable')][string]$Channel,
    [Parameter(Mandatory)][ValidateSet('regular', 'standalone', 'electron')][string]$Variant
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = Split-Path $PSScriptRoot -Parent
$config = Get-Content "$root/apps/clipline-app/tauri.conf.json" -Raw | ConvertFrom-Json
$version = $config.version
$suffix = if ($Variant -eq 'regular') { '' } else { "-$Variant" }
$tag = if ($Channel -eq 'stable') { "v$version" } else { 'nightly' }
$name = "Clipline_${version}_x64$suffix-setup.exe"
$manifest = Get-Content "$root/dist/latest$suffix.json" -Raw | ConvertFrom-Json
$platform = $manifest.platforms.'windows-x86_64'
if ($manifest.version -cne $version -or
    $platform.url -cne "https://github.com/Clipline-CC/clipline/releases/download/$tag/$name" -or
    $platform.signature -cne (Get-Content "$root/dist/$name.sig" -Raw).Trim()) {
    throw "Unexpected $Channel $Variant updater metadata."
}
$keyText = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($config.plugins.updater.pubkey))
$key = ($keyText.Trim() -split '\r?\n')[-1]
cargo run --locked --release --target-dir "$root/target/updater-verifier" `
    --manifest-path "$PSScriptRoot/verify-updater/Cargo.toml" -- `
    $key $platform.signature "$root/dist/$name"
if ($LASTEXITCODE -ne 0) { throw "Invalid $Channel $Variant installer signature." }
