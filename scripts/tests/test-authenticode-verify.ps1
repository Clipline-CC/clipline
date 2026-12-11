# Exercises scripts/sign-authenticode.ps1 without Azure: the verifier must
# reject unsigned files and other publishers, and signing must refuse to start
# without the release-signing configuration.
$ErrorActionPreference = 'Stop'
$workspace = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))
$script = Join-Path $workspace 'scripts/sign-authenticode.ps1'
$root = Join-Path $workspace "target/authenticode-test-$([Guid]::NewGuid().ToString('N'))"
New-Item -ItemType Directory -Path $root -Force | Out-Null

function Assert-Throws([scriptblock]$Action, [string]$Pattern, [string]$Case) {
    try { & $Action } catch {
        if ($_.Exception.Message -notmatch $Pattern) {
            throw "$Case failed with the wrong error: $($_.Exception.Message)"
        }
        Write-Host "ok - $Case"
        return
    }
    throw "$Case did not fail."
}

try {
    $unsigned = Join-Path $root 'unsigned file.dll'
    [IO.File]::WriteAllBytes($unsigned, [byte[]](0x4D, 0x5A) + [byte[]]::new(510))
    Assert-Throws { & $script -VerifyOnly $unsigned } 'not validly signed' 'unsigned file is rejected'

    $otherPublisher = Join-Path $PSHOME 'pwsh.exe'
    Assert-Throws { & $script -VerifyOnly $otherPublisher } 'signer subject' 'another publisher is rejected'

    Assert-Throws { & $script -VerifyOnly (Join-Path $root 'missing.exe') } 'does not exist' 'missing file is rejected'

    $saved = @{}
    foreach ($name in 'ARTIFACT_SIGNING_ENDPOINT', 'ARTIFACT_SIGNING_ACCOUNT', 'ARTIFACT_SIGNING_PROFILE') {
        $saved[$name] = [Environment]::GetEnvironmentVariable($name)
        [Environment]::SetEnvironmentVariable($name, $null)
    }
    try {
        Assert-Throws { & $script $unsigned } 'ARTIFACT_SIGNING_ENDPOINT' 'signing needs the release-signing configuration'
    } finally {
        foreach ($name in $saved.Keys) { [Environment]::SetEnvironmentVariable($name, $saved[$name]) }
    }
} finally {
    Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue
}
