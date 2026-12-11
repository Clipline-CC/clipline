<#
.SYNOPSIS
Authenticode-signs files through Azure Artifact Signing, then verifies them.

.DESCRIPTION
The one signing entry point for Clipline releases. Tauri's bundle.windows.signCommand
and the FFmpeg runtime workflow both call it. Each file is signed with a SHA-256
digest and an RFC 3161 timestamp, then must verify as Valid, timestamped, and signed
by the reviewed publisher. A file that fails any check fails the script.

Signing authenticates only through the Azure CLI credential left by azure/login in the
protected release-signing environment. It reads ARTIFACT_SIGNING_ENDPOINT,
ARTIFACT_SIGNING_ACCOUNT and ARTIFACT_SIGNING_PROFILE from that environment.

-VerifyOnly checks existing signatures without Azure access.
#>
[CmdletBinding()]
param(
    [switch]$VerifyOnly,
    [Parameter(Mandatory, Position = 0, ValueFromRemainingArguments)]
    [string[]]$Path
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# The reviewed publisher. Artifact Signing certificates rotate every few days, but
# the subject comes from the validated identity and stays fixed.
$ExpectedSubject = 'CN=Dain Im, O=Dain Im, L=Fort Lee, S=nj, C=US'

# Supply-chain pins: upgrade a package by changing its version and all of its hashes
# together after review. These versions match azure/artifact-signing-action v2.0.0,
# which the 2026-12-11 smoke test proved against the Clipline profile.
$NuGetBase = 'https://api.nuget.org/v3-flatcontainer/'
$Packages = @(
    [ordered]@{
        Id = 'microsoft.windows.sdk.buildtools'
        Version = '10.0.26100.4188'
        Sha256 = '180deb372659029864c10a0c04787833234d64aacd1d2c0661d2c00295d8e022'
        Files = [ordered]@{
            'bin/10.0.26100.0/x64/signtool.exe' = '0e2896a643540cad3b7078c796c2135911d224f3e76a8284b71673d621220921'
        }
    },
    [ordered]@{
        Id = 'microsoft.artifactsigning.client'
        Version = '1.0.128'
        Sha256 = '74bd7d27e6ce1051409c38d9b46bc8df0400ecd643d51ffbf2ac00869061e40b'
        Files = [ordered]@{
            'bin/x64/Azure.CodeSigning.Dlib.dll' = '2d4c1bbc87467b3ac25bbc49df58cc8b36a0f92b3e21aa98bbbad08a4d7c98ba'
            'bin/x64/Azure.CodeSigning.Dlib.Core.dll' = '1d94ffa09144d9d6d9789d135a772e62356fb89e946af72a6e7f7c7aaebc070c'
        }
    }
)

function Get-Sha256([string]$File) {
    (Get-FileHash -LiteralPath $File -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Resolve-Target([string]$Candidate) {
    if (-not (Test-Path -LiteralPath $Candidate -PathType Leaf)) {
        throw "File to sign or verify does not exist: $Candidate"
    }
    (Resolve-Path -LiteralPath $Candidate).ProviderPath
}

function Get-PinnedTool([System.Collections.IDictionary]$Package, [string]$Root) {
    $directory = Join-Path $Root "$($Package.Id).$($Package.Version)"
    $nupkg = "$directory.nupkg"
    if (-not (Test-Path -LiteralPath $directory -PathType Container)) {
        $url = "$NuGetBase$($Package.Id)/$($Package.Version)/$($Package.Id).$($Package.Version).nupkg"
        Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $nupkg
        $actual = Get-Sha256 $nupkg
        if ($actual -cne $Package.Sha256) {
            Remove-Item -LiteralPath $nupkg -Force
            throw "$($Package.Id) $($Package.Version) SHA-256 mismatch: expected $($Package.Sha256), got $actual."
        }
        $staging = "$directory.partial"
        Remove-Item -LiteralPath $staging -Recurse -Force -ErrorAction SilentlyContinue
        Expand-Archive -LiteralPath $nupkg -DestinationPath $staging
        Move-Item -LiteralPath $staging -Destination $directory
    }
    # Re-check the executables on every call: Tauri invokes this script once per file.
    foreach ($relative in $Package.Files.Keys) {
        $file = Join-Path $directory $relative
        if (-not (Test-Path -LiteralPath $file -PathType Leaf)) {
            throw "$($Package.Id) is missing $relative."
        }
        $actual = Get-Sha256 $file
        if ($actual -cne $Package.Files[$relative]) {
            throw "$($Package.Id) $relative SHA-256 mismatch: expected $($Package.Files[$relative]), got $actual."
        }
    }
    $directory
}

function Get-RequiredSetting([string]$Name) {
    $value = [Environment]::GetEnvironmentVariable($Name)
    if ([string]::IsNullOrWhiteSpace($value)) {
        throw "$Name is not set. Signing runs only inside the release-signing environment."
    }
    $value
}

function Assert-ClipLineSignature([string]$File, [string]$SignTool) {
    $signature = Get-AuthenticodeSignature -LiteralPath $File
    if ($signature.Status -ne 'Valid') {
        throw "$File is not validly signed: $($signature.Status) $($signature.StatusMessage)"
    }
    $subject = $signature.SignerCertificate.Subject
    if ($subject -cne $ExpectedSubject) {
        throw "$File has an unexpected signer subject: '$subject' (expected '$ExpectedSubject')."
    }
    if ($null -eq $signature.TimeStamperCertificate) {
        throw "$File is signed without an RFC 3161 timestamp."
    }
    if ($SignTool) {
        & $SignTool @('verify', '/pa', '/q', $File)
        if ($LASTEXITCODE -ne 0) { throw "signtool verify /pa rejected $File." }
    }
    Write-Host "Verified Authenticode signature: $File"
}

$targets = @($Path | ForEach-Object { Resolve-Target $_ })

if ($VerifyOnly) {
    foreach ($target in $targets) { Assert-ClipLineSignature $target $null }
    return
}

# Check configuration before downloading anything.
$endpoint = Get-RequiredSetting 'ARTIFACT_SIGNING_ENDPOINT'
$account = Get-RequiredSetting 'ARTIFACT_SIGNING_ACCOUNT'
$profileName = Get-RequiredSetting 'ARTIFACT_SIGNING_PROFILE'

$scratch = if ($env:RUNNER_TEMP) { $env:RUNNER_TEMP } else { $env:TEMP }
$toolRoot = Join-Path $scratch 'clipline-authenticode'
New-Item -ItemType Directory -Path $toolRoot -Force | Out-Null
$buildTools = Get-PinnedTool $Packages[0] $toolRoot
$client = Get-PinnedTool $Packages[1] $toolRoot
$signTool = Join-Path $buildTools 'bin/10.0.26100.0/x64/signtool.exe'
$dlib = Join-Path $client 'bin/x64/Azure.CodeSigning.Dlib.dll'

$metadata = Join-Path $toolRoot "metadata-$([Guid]::NewGuid().ToString('N')).json"
[ordered]@{
    Endpoint = $endpoint
    CodeSigningAccountName = $account
    CertificateProfileName = $profileName
    ExcludeCredentials = @(
        'EnvironmentCredential',
        'WorkloadIdentityCredential',
        'ManagedIdentityCredential',
        'SharedTokenCacheCredential',
        'VisualStudioCredential',
        'VisualStudioCodeCredential',
        'AzurePowerShellCredential',
        'AzureDeveloperCliCredential',
        'InteractiveBrowserCredential'
    )
} | ConvertTo-Json | Set-Content -LiteralPath $metadata -Encoding utf8NoBOM

try {
    foreach ($target in $targets) {
        & $signTool @(
            'sign', '/v',
            '/fd', 'SHA256',
            '/tr', 'http://timestamp.acs.microsoft.com',
            '/td', 'SHA256',
            '/dlib', $dlib,
            '/dmdf', $metadata,
            $target
        )
        if ($LASTEXITCODE -ne 0) { throw "signtool sign failed for $target (exit $LASTEXITCODE)." }
        Assert-ClipLineSignature $target $signTool
    }
} finally {
    Remove-Item -LiteralPath $metadata -Force -ErrorAction SilentlyContinue
}
