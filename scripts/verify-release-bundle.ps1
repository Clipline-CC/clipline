# Verify the final bytes, outside Azure login and before exposing the updater key.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = Split-Path $PSScriptRoot -Parent
$signer = Join-Path $PSScriptRoot 'sign-authenticode.ps1'
$base = "Clipline_$($env:RELEASE_VERSION)_x64"
$sevenZip = Join-Path $env:ProgramFiles '7-Zip/7z.exe'
& $signer -VerifyOnly "$root/dist/$base-electron-setup.exe"

function Test-Binary([IO.FileInfo]$File) {
    if ($File.Extension -in '.exe', '.dll') { return $true }
    $stream = $File.OpenRead()
    try { return $stream.ReadByte() -eq 0x4D -and $stream.ReadByte() -eq 0x5A }
    finally { $stream.Dispose() }
}

foreach ($variant in 'regular', 'standalone') {
    $suffix = if ($variant -eq 'standalone') { '-standalone' } else { '' }
    $installer = "$root/dist/$base$suffix-setup.exe"
    & $signer -VerifyOnly $installer
    $dir = Join-Path $env:RUNNER_TEMP "verify-$variant-$([guid]::NewGuid())"
    & $sevenZip x $installer "-o$dir" -y | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "7-Zip failed for $variant." }

    $expected = @{
        'clipline-app.exe' = "$variant.exe"
        'clipline-plugin-host.exe' = 'worker.exe'
    }
    foreach ($name in $expected.Keys) {
        $receipt = "$root/target/release/$variant-$($expected[$name]).sha256"
        if ((Get-FileHash -LiteralPath "$dir/$name").Hash -cne (Get-Content $receipt -Raw).Trim()) {
            throw "Unexpected $name in $variant installer."
        }
    }

    $bootstrapper = '$TEMP/MicrosoftEdgeWebview2Setup.exe'
    if ($variant -eq 'standalone') {
        if (Test-Path -LiteralPath "$dir/$bootstrapper") { throw 'Standalone contains a bootstrapper.' }
        & "$PSScriptRoot/verify-ffmpeg-resource.ps1" -ResourceDirectory "$dir/ffmpeg"
        $originalCount = @(Get-ChildItem "$root/apps/clipline-app/wv2" -File -Recurse -Force).Count
        $extractedCount = @(Get-ChildItem "$dir/wv2" -File -Recurse -Force).Count
        if ($extractedCount -ne $originalCount -or !(Test-Path -LiteralPath "$dir/wv2/msedgewebview2.exe" -PathType Leaf)) {
            throw 'Standalone is missing WebView2.'
        }
    } elseif ((Test-Path "$dir/ffmpeg") -or (Test-Path "$dir/wv2") -or
              !(Test-Path -LiteralPath "$dir/$bootstrapper" -PathType Leaf)) {
        throw 'Regular installer must contain only the WebView2 bootstrapper as its runtime.'
    }

    foreach ($file in Get-ChildItem -LiteralPath $dir -File -Recurse -Force) {
        $relative = [IO.Path]::GetRelativePath($dir, $file.FullName).Replace('\', '/')
        if ($relative.StartsWith('wv2/')) {
            # The reviewed CAB includes third-party components such as Widevine.
            $source = "$root/apps/clipline-app/$relative"
            if ((Get-FileHash -LiteralPath $source).Hash -cne (Get-FileHash -LiteralPath $file.FullName).Hash) {
                throw "WebView2 payload changed: $relative"
            }
            if ((Test-Binary $file) -and (Get-AuthenticodeSignature -LiteralPath $file.FullName).Status -ne 'Valid') {
                throw "Invalid WebView2 signature: $relative"
            }
        } elseif ($relative -ceq $bootstrapper) {
            $signature = Get-AuthenticodeSignature -LiteralPath $file.FullName
            if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -cnotmatch '^CN=Microsoft Corporation,') {
                throw 'Invalid Microsoft WebView2 bootstrapper.'
            }
        } elseif (Test-Binary $file) {
            & $signer -VerifyOnly $file.FullName
        }
    }
}
