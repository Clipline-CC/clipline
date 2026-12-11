# Tauri invokes this from the app directory and from NSIS !uninstfinalize.
param([Parameter(Mandatory)][string]$Path)
$ErrorActionPreference = 'Stop'
$file = Get-Item -LiteralPath $Path
$signer = Join-Path $PSScriptRoot 'sign-authenticode.ps1'
$root = Split-Path $PSScriptRoot -Parent
$variant = $env:CLIPLINE_BUNDLE_VARIANT
if ($file.FullName -match '[\\/](ffmpeg|wv2)[\\/]') {
    throw "Tauri attempted to re-sign a pinned runtime: $file"
}
# makensis resolves built-in plugins from its own directory before the installer
# hooks load. Use Tauri's job-local tools, never the user's shared plugin cache.
$plugins = "$root/target/.tauri/NSIS/Plugins/x86-unicode"
if ($file.Name -eq 'NSISdl.dll') {
    # Tauri 2.11.2 misses nsExec, used by the installer and uninstaller hooks.
    $plugin = Join-Path $file.DirectoryName 'nsExec.dll'
    if ((Get-FileHash -LiteralPath $plugin).Hash -ne 'b121689861b506dbc9c3797b49bc8a90d555cb7db58cb959165cc758391c00bb') {
        throw 'Unexpected NSIS nsExec plugin.'
    }
    & $signer $plugin
    Copy-Item -LiteralPath $plugin -Destination "$plugins/nsExec.dll" -Force
}
# Tauri restores the unsigned app after bundling. Capture its identity here.
$inputName = switch ($file.Name) {
    'clipline-app.exe' { "$variant.exe" }
    'clipline-plugin-host-x86_64-pc-windows-msvc.exe' { 'worker.exe' }
}
if ($inputName) {
    $inputPath = "$root/unsigned/$inputName"
    $actual = (Get-FileHash -LiteralPath $file.FullName).Hash
    if ($actual -ne (Get-FileHash -LiteralPath $inputPath).Hash) {
        # Some links contain Tauri's marker. The NSIS bundle changes just UNK to NSS.
        $bytes = [IO.File]::ReadAllBytes($inputPath)
        $marker = '__TAURI_BUNDLE_TYPE_VAR_UNK'
        $offset = [Text.Encoding]::ASCII.GetString($bytes).IndexOf($marker, [StringComparison]::Ordinal)
        if ($inputName -eq 'worker.exe' -or $offset -lt 0) { throw "Wrong input for $inputName." }
        [Text.Encoding]::ASCII.GetBytes('NSS').CopyTo($bytes, $offset + $marker.Length - 3)
        if ($actual -ne [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes))) {
            throw "Wrong unsigned input for $variant $($file.Name)."
        }
    }
}
& $signer $file.FullName
if ($file.Name -in 'NSISdl.dll', 'StartMenu.dll', 'System.dll', 'nsDialogs.dll') {
    Copy-Item -LiteralPath $file.FullName -Destination "$plugins/$($file.Name)" -Force
}
if ($inputName) {
    (Get-FileHash -LiteralPath $file.FullName).Hash | Set-Content "$root/target/release/$variant-$inputName.sha256"
}
