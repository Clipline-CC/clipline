param([string]$SignatureVerifier)

$ErrorActionPreference = 'Stop'
$workspace = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))
$workflow = Get-Content -LiteralPath "$workspace/.github/workflows/_sign-release.yml" -Raw
# Exercise the exact key-bearing step independently, without Azure credentials.
$step = ($workflow -split '(?m)^      - name: ' | Where-Object { $_.StartsWith('Sign updater artifacts') })
if (!$step) { throw 'Missing updater signing step.' }
$run = [regex]::Match($step, '(?m)^        run: \|\r?\n((?:          .*\r?\n|\r?\n)+)')
if (!$run.Success) { throw 'Missing updater signing commands.' }
$sign = [scriptblock]::Create([regex]::Replace($run.Groups[1].Value, '(?m)^          ', ''))
$cli = & "$workspace/scripts/install-pinned-tauri-cli.ps1" | ConvertFrom-Json
$env:RELEASE_SIGNER = Join-Path $cli.cargo_tauri_directory 'cargo-tauri.exe'
if (!$SignatureVerifier) {
    $target = "$workspace/target/updater-verifier"
    cargo build --locked --release --target-dir $target --manifest-path "$workspace/scripts/verify-updater/Cargo.toml"
    if ($LASTEXITCODE -ne 0) { throw 'Could not build the updater signature verifier.' }
    $SignatureVerifier = "$target/release/verify-updater.exe"
}
$version = (Get-Content "$workspace/apps/clipline-app/tauri.conf.json" -Raw | ConvertFrom-Json).version
$commit = git -C $workspace rev-parse HEAD
$root = Join-Path $workspace "target/signing-test-$([Guid]::NewGuid().ToString('N'))"

# Exercise Tauri's callback with a local stand-in for the Azure process. No
# production bypass switch, certificate or signing identity is needed.
$fixture = Join-Path $root 'callback'
New-Item -ItemType Directory -Path "$fixture/scripts", "$fixture/unsigned", "$fixture/target/release" | Out-Null
Copy-Item "$workspace/scripts/sign-bundle-file.ps1" "$fixture/scripts/"
Set-Content "$fixture/scripts/sign-authenticode.ps1" 'param($Path) Add-Content -LiteralPath $Path -Value "signed"'
$hook = "$fixture/scripts/sign-bundle-file.ps1"
$app = "$fixture/clipline-app.exe"
$env:CLIPLINE_BUNDLE_VARIANT = 'regular'
Set-Content "$fixture/unsigned/regular.exe" 'app __TAURI_BUNDLE_TYPE_VAR_UNK'
Set-Content $app 'other __TAURI_BUNDLE_TYPE_VAR_NSS'
$rejected = $false
try { & $hook $app } catch { $rejected = $_.Exception.Message -like 'Wrong unsigned input*' }
if (!$rejected) { throw 'Callback signed the wrong app variant.' }
Set-Content $app 'app __TAURI_BUNDLE_TYPE_VAR_NSS'
& $hook $app
$receipt = (Get-Content "$fixture/target/release/regular-regular.exe.sha256" -Raw).Trim()
if ($receipt -ne (Get-FileHash $app).Hash -or !(Select-String -Path $app -Pattern 'signed')) {
    throw 'Callback must record the signed app after the NSIS marker patch.'
}
Set-Content "$fixture/NSISdl.dll" 'plugin'
Set-Content "$fixture/nsExec.dll" 'unexpected plugin'
$rejected = $false
try { & $hook "$fixture/NSISdl.dll" } catch { $rejected = $_.Exception.Message -like 'Unexpected NSIS*' }
if (!$rejected) { throw 'Callback accepted the wrong nsExec plugin.' }

$plugins = New-Item -ItemType Directory "$fixture/target/.tauri/NSIS/Plugins/x86-unicode" -Force
Set-Content "$fixture/System.dll" 'plugin'
& $hook "$fixture/System.dll"
if (!(Select-String -Path "$plugins/System.dll" -Pattern 'signed')) {
    throw 'makensis would load the unsigned plugin.'
}
New-Item -ItemType Directory "$fixture/wv2" | Out-Null
Set-Content "$fixture/wv2/vendor.dll" 'pinned'
$rejected = $false
try { & $hook "$fixture/wv2/vendor.dll" } catch { $rejected = $_.Exception.Message -like '*pinned runtime*' }
if (!$rejected) { throw 'Callback accepted a pinned runtime for signing.' }

foreach ($channel in @('nightly', 'stable')) {
    $directory = Join-Path $root $channel
    New-Item -ItemType Directory -Path "$directory/dist", "$directory/temp" -Force | Out-Null
    Set-Content "$directory/notes.md" 'Throwaway signing regression.'
    Set-Content "$directory/dist/Clipline_${version}_x64-setup.exe" 'regular payload'
    Set-Content "$directory/dist/Clipline_${version}_x64-standalone-setup.exe" 'different standalone payload'
    Set-Content "$directory/dist/Clipline_${version}_x64-electron-setup.exe" 'different Electron payload'
    $env:RELEASE_CHANNEL = $channel
    $env:GITHUB_REF_NAME = if ($channel -eq 'nightly') { "nightly-v$version" } else { "v$version" }
    $env:GITHUB_REPOSITORY = 'Clipline-CC/clipline'
    $env:RUNNER_TEMP = "$directory/temp"
    $env:RELEASE_VERSION = $version
    Push-Location $directory
    try {
        $key = "$directory/throwaway.key"
        & $env:RELEASE_SIGNER signer generate --ci -p '' -w $key *> $null
        if ($LASTEXITCODE -ne 0) { throw 'Throwaway key generation failed.' }
        $env:TAURI_SIGNING_PRIVATE_KEY = (Get-Content -LiteralPath $key -Raw).Trim()
        $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = ''
        $stale = "dist/Clipline_${version}_x64-setup.exe.sig"
        Set-Content $stale 'stale'
        $rejected = $false
        try { & $sign *> $null } catch { $rejected = $_.Exception.Message -like '*unexpected*' }
        if (!$rejected) { throw 'Updater signing accepted an unexpected sidecar.' }
        Remove-Item -LiteralPath $stale
        & $sign *> $null
        & "$workspace/scripts/prepare-nightly-assets.ps1" -Tag $env:GITHUB_REF_NAME -Commit $commit `
            -Channel $channel -ReleaseDirectory ([IO.Path]::GetRelativePath($workspace, "$directory/dist")) `
            -NotesPath "$directory/notes.md"
        if (@(Get-ChildItem dist -File).Count -ne 10) { throw 'Expected ten assets.' }
        $publicText = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String((Get-Content "$key.pub" -Raw).Trim()))
        $publicKey = @($publicText -split '\r?\n' | Where-Object { $_ -and -not $_.StartsWith('untrusted comment:') })[0]
        $tag = if ($channel -eq 'nightly') { 'nightly' } else { "v$version" }
        foreach ($suffix in @('', '-standalone', '-electron')) {
            $manifestName = "latest$suffix.json"
            $manifest = Get-Content "dist/$manifestName" -Raw | ConvertFrom-Json
            $platform = $manifest.platforms.'windows-x86_64'
            $name = "Clipline_${version}_x64$suffix-setup.exe"
            if ($platform.url -cne "https://github.com/Clipline-CC/clipline/releases/download/$tag/$name") {
                throw "Wrong $channel $manifestName installer URL."
            }
            $installer = "dist/$name"
            if ($platform.signature -cne (Get-Content "$installer.sig" -Raw).Trim()) { throw 'Manifest signature differs from sidecar.' }
            # Keep the bytes identical so only the signed installer name differs.
            $otherSuffix = if ($suffix) { '' } else { '-electron' }
            $renamed = "$directory/temp/Clipline_${version}_x64$otherSuffix-setup.exe"
            Copy-Item -LiteralPath $installer -Destination $renamed -Force
            & $SignatureVerifier $publicKey $platform.signature $renamed 2>$null
            if ($LASTEXITCODE -eq 0) { throw 'Verifier accepted an installer renamed to another family.' }
            & $SignatureVerifier $publicKey $platform.signature $installer
            if ($LASTEXITCODE -ne 0) { throw 'Manifest does not verify its installer.' }
        }
    } finally {
        Pop-Location
        Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY, Env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD -ErrorAction SilentlyContinue
    }
}
Write-Host 'Nightly and Stable updater signing checks passed with throwaway keys.'
