<#
.SYNOPSIS
Builds Clipline's re-signed LGPL FFmpeg runtime release from the pinned upstream build.

.DESCRIPTION
Runs in two phases around Authenticode signing in .github/workflows/ffmpeg-runtime.yml.

Prepare (no Azure): downloads the BtbN archive named by apps/clipline-app/ffmpeg-upstream.json,
verifies its size and SHA-256 and every pinned file, and stages exactly those files under
<OutputDirectory>/stage/<archive_root>/. The PE files to sign are listed in sign-list.txt.

Package (after signing, no Azure): requires every staged PE to carry a valid signature from
the reviewed publisher and every other file to be byte-identical to upstream. It repacks the
same layout into a zip and adds NOTICE.md, the FFmpeg source and the FFmpeg-Builds snapshot,
SOURCES.md, manifest-fragment.json and SHA256SUMS under <OutputDirectory>/release/.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateSet('Prepare', 'Package')][string]$Phase,
    [Parameter(Mandatory)][ValidatePattern('^ffmpeg-runtime-[1-9][0-9]*$')][string]$Tag,
    [Parameter(Mandatory)][string]$OutputDirectory,
    [string]$UpstreamManifest = (Join-Path $PSScriptRoot '../apps/clipline-app/ffmpeg-upstream.json'),
    # Tests pass a local archive instead of downloading the pinned one.
    [string]$ArchivePath,
    # Tests skip the network-only source collection.
    [switch]$SkipSources,
    [string]$Repository = 'Clipline-CC/clipline'
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

function Get-Sha256([string]$File) {
    (Get-FileHash -LiteralPath $File -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Assert-PinnedFile([string]$File, [long]$Size, [string]$Sha256, [string]$Label) {
    $item = Get-Item -LiteralPath $File
    if ($item.Length -ne $Size) { throw "$Label size mismatch: expected $Size, got $($item.Length)." }
    $actual = Get-Sha256 $File
    if ($actual -cne $Sha256.ToLowerInvariant()) { throw "$Label SHA-256 mismatch: expected $Sha256, got $actual." }
}

function Test-PortableExecutable([string]$Name) {
    $Name -match '\.(exe|dll)$'
}

$upstream = Get-Content -LiteralPath $UpstreamManifest -Raw | ConvertFrom-Json
if ([int]$upstream.schema_version -ne 1) { throw 'ffmpeg-upstream.json schema_version must be 1.' }
$root = [string]$upstream.archive_root
$files = @($upstream.files)
foreach ($file in $files) {
    foreach ($part in @([string]$file.archive_path, [string]$file.staged_name)) {
        if ($part -match '(^|[\\/])\.\.([\\/]|$)' -or [IO.Path]::IsPathRooted($part)) {
            throw "Unsafe upstream path: $part"
        }
    }
}

New-Item -ItemType Directory -Path $OutputDirectory -Force | Out-Null
$out = (Resolve-Path -LiteralPath $OutputDirectory).ProviderPath
$stage = Join-Path $out 'stage'
$signList = Join-Path $out 'sign-list.txt'

if ($Phase -eq 'Prepare') {
    if (Test-Path -LiteralPath $stage) { throw "Stage directory already exists: $stage" }
    $archive = if ($ArchivePath) { (Resolve-Path -LiteralPath $ArchivePath).ProviderPath } else {
        $download = Join-Path $out ([string]$upstream.archive_name)
        Invoke-WebRequest -UseBasicParsing -Uri ([string]$upstream.archive_url) -OutFile $download
        $download
    }
    Assert-PinnedFile $archive ([long]$upstream.archive_size) ([string]$upstream.archive_sha256) 'Upstream archive'

    $zip = [IO.Compression.ZipFile]::OpenRead($archive)
    try {
        foreach ($file in $files) {
            $entryName = "$root/$($file.archive_path)".Replace('\', '/')
            $entries = @($zip.Entries | Where-Object { $_.FullName -ceq $entryName })
            if ($entries.Count -ne 1) { throw "Upstream archive must contain exactly one $entryName." }
            $target = Join-Path $stage "$root/$($file.archive_path)"
            New-Item -ItemType Directory -Path (Split-Path -Parent $target) -Force | Out-Null
            [IO.Compression.ZipFileExtensions]::ExtractToFile($entries[0], $target)
            Assert-PinnedFile $target ([long]$file.size) ([string]$file.sha256) "Upstream $($file.archive_path)"
        }
    } finally {
        $zip.Dispose()
    }

    $pe = @($files | Where-Object { Test-PortableExecutable ([string]$_.staged_name) } |
        ForEach-Object { Join-Path $stage "$root/$($_.archive_path)" })
    if ($pe.Count -eq 0) { throw 'Upstream build has no PE files to sign.' }
    Set-Content -LiteralPath $signList -Value $pe -Encoding utf8NoBOM
    Write-Host "Staged $($files.Count) pinned files; $($pe.Count) PE files to sign."
    return
}

# Package
$release = Join-Path $out 'release'
if (Test-Path -LiteralPath $release) { throw "Release directory already exists: $release" }
New-Item -ItemType Directory -Path $release | Out-Null

$signer = Join-Path $PSScriptRoot 'sign-authenticode.ps1'
$allowed = foreach ($file in $files) {
    $staged = Join-Path $stage "$root/$($file.archive_path)"
    if (Test-PortableExecutable ([string]$file.staged_name)) {
        & $signer -VerifyOnly $staged
        if ((Get-Item -LiteralPath $staged).Length -le [long]$file.size) {
            throw "$($file.archive_path) did not grow when signed."
        }
    } else {
        Assert-PinnedFile $staged ([long]$file.size) ([string]$file.sha256) "Unmodified $($file.archive_path)"
    }
    [ordered]@{
        archive_path = [string]$file.archive_path
        staged_name = [string]$file.staged_name
        size = (Get-Item -LiteralPath $staged).Length
        sha256 = Get-Sha256 $staged
        upstream_size = [long]$file.size
        upstream_sha256 = ([string]$file.sha256).ToLowerInvariant()
    }
}
$allowed = @($allowed)

$archiveName = "clipline-$Tag-$($upstream.archive_name)"
$archive = Join-Path $release $archiveName
$stream = [IO.File]::Open($archive, [IO.FileMode]::CreateNew)
try {
    $zip = [IO.Compression.ZipArchive]::new($stream, [IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($file in $allowed) {
            $entryName = "$root/$($file.archive_path)".Replace('\', '/')
            $staged = Join-Path $stage "$root/$($file.archive_path)"
            [IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                $zip, $staged, $entryName, [IO.Compression.CompressionLevel]::Optimal) | Out-Null
        }
    } finally {
        $zip.Dispose()
    }
} finally {
    $stream.Dispose()
}

$releaseUrl = "https://github.com/$Repository/releases/tag/$Tag"
$fileRows = ($allowed | ForEach-Object {
    "| ``$($_.staged_name)`` | ``$($_.upstream_sha256)`` | ``$($_.sha256)`` |"
}) -join "`n"
$notice = @"
# Clipline FFmpeg runtime ($Tag)

This is FFmpeg as built by [$($upstream.provider)]($($upstream.builds_repository)) in release
``$($upstream.release_tag)``, re-signed with Authenticode by Clipline so that Windows Smart App
Control and App Control policies allow it to load. **The code is otherwise unmodified**: Clipline
appended a signature to each executable and DLL and changed nothing else.

- Upstream archive: $($upstream.archive_url)
  (SHA-256 ``$($upstream.archive_sha256)``)
- FFmpeg source: $($upstream.ffmpeg_repository)/commit/$($upstream.ffmpeg_commit)
- Build scripts: $($upstream.builds_repository)/tree/$($upstream.builds_commit)
- FFmpeg version: ``$($upstream.version_line)``

FFmpeg is licensed under the GNU Lesser General Public License version 3 or later (this build
uses ``--enable-version3``); see ``LICENSE.txt`` inside the archive. The corresponding source is
attached to this release: the FFmpeg source tree and the FFmpeg-Builds scripts at the exact
revisions above, and ``SOURCES.md`` pinning the repository and commit of every third-party
library those scripts build.

## Using a modified FFmpeg with Clipline

Clipline only runs this runtime after verifying the hashes below. To run your own build of
FFmpeg (for example, one built from the attached source with your changes), set the
``CLIPLINE_FFMPEG`` environment variable to the absolute path of your ``ffmpeg.exe`` and start
Clipline normally (not elevated). Clipline then uses that executable instead.

## Files

| File | Upstream SHA-256 | Re-signed SHA-256 |
|---|---|---|
$fileRows
"@
Set-Content -LiteralPath (Join-Path $release 'NOTICE.md') -Value $notice -Encoding utf8NoBOM

if (-not $SkipSources) {
    $ffmpegSource = Join-Path $release "ffmpeg-source-$($upstream.ffmpeg_commit).tar.gz"
    Invoke-WebRequest -UseBasicParsing -OutFile $ffmpegSource `
        -Uri "https://codeload.github.com/FFmpeg/FFmpeg/tar.gz/$($upstream.ffmpeg_commit)"
    $buildsSource = Join-Path $release "ffmpeg-builds-$($upstream.builds_commit).tar.gz"
    Invoke-WebRequest -UseBasicParsing -OutFile $buildsSource `
        -Uri "https://codeload.github.com/BtbN/FFmpeg-Builds/tar.gz/$($upstream.builds_commit)"

    $scripts = Join-Path $out 'builds-scripts'
    New-Item -ItemType Directory -Path $scripts | Out-Null
    tar -xzf $buildsSource -C $scripts
    if ($LASTEXITCODE -ne 0) { throw 'Could not extract the FFmpeg-Builds snapshot.' }
    $scriptsRoot = @(Get-ChildItem -LiteralPath $scripts -Directory)
    if ($scriptsRoot.Count -ne 1) { throw 'Unexpected FFmpeg-Builds snapshot layout.' }
    $scriptsD = Join-Path $scriptsRoot[0].FullName 'scripts.d'
    $rows = foreach ($script in Get-ChildItem -LiteralPath $scriptsD -Recurse -Filter '*.sh' -File | Sort-Object FullName) {
        $relative = $script.FullName.Substring($scriptsD.Length + 1).Replace('\', '/')
        $vars = @{}
        foreach ($match in [regex]::Matches((Get-Content -LiteralPath $script.FullName -Raw), '(?m)^SCRIPT_([A-Z]+)(\d*)="([^"]*)"')) {
            $vars["$($match.Groups[1].Value)$($match.Groups[2].Value)"] = $match.Groups[3].Value
        }
        foreach ($suffix in @('', '2', '3', '4', '5')) {
            if ($vars.ContainsKey("REPO$suffix")) {
                $revision = @('COMMIT', 'REV', 'HGREV', 'SVNREV') |
                    Where-Object { $vars.ContainsKey("$_$suffix") } |
                    ForEach-Object { "$($_.ToLowerInvariant()) ``$($vars["$_$suffix"])``" } |
                    Select-Object -First 1
                if (-not $revision) { throw "No exact pinned revision for $($vars["REPO$suffix"]) in $relative." }
                "| ``$relative`` | $($vars["REPO$suffix"]) | $revision |"
            }
        }
    }
    if (@($rows).Count -lt 10) { throw 'Too few sources parsed from FFmpeg-Builds scripts.d.' }
    $sources = @"
# Third-party sources for $Tag

Every library that the pinned FFmpeg-Builds revision
[``$($upstream.builds_commit)``]($($upstream.builds_repository)/tree/$($upstream.builds_commit)) can
build, with the exact repository and revision its script fetches. The ``win64-lgpl-shared``
variant builds the subset that each script's ``ffbuild_enabled`` allows; GPL-only and nonfree
components (for example x264, x265 and fdk-aac) are disabled, as the configuration recorded in
``ffmpeg-upstream.json`` requires. The scripts themselves are attached as
``ffmpeg-builds-$($upstream.builds_commit).tar.gz``.

| Script | Repository | Revision |
|---|---|---|
$($rows -join "`n")
"@
    Set-Content -LiteralPath (Join-Path $release 'SOURCES.md') -Value $sources -Encoding utf8NoBOM
}

$fragment = [ordered]@{
    provider = "$Repository (re-signed $($upstream.provider))"
    release_tag = $Tag
    archive_name = $archiveName
    archive_url = "https://github.com/$Repository/releases/download/$Tag/$archiveName"
    archive_sha256 = Get-Sha256 $archive
    archive_size = (Get-Item -LiteralPath $archive).Length
    archive_root = $root
    version_line = [string]$upstream.version_line
    source_offer_url = $releaseUrl
    ffmpeg_source_url = "$($upstream.ffmpeg_repository)/commit/$($upstream.ffmpeg_commit)"
    allowed_files = @($allowed | ForEach-Object {
        [ordered]@{ archive_path = $_.archive_path; staged_name = $_.staged_name; size = $_.size; sha256 = $_.sha256 }
    })
}
$fragment | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $out 'manifest-fragment.json') -Encoding utf8NoBOM
Copy-Item -LiteralPath (Join-Path $out 'manifest-fragment.json') -Destination (Join-Path $release 'manifest-fragment.json')

$sums = Get-ChildItem -LiteralPath $release -File | Sort-Object Name | ForEach-Object {
    "$(Get-Sha256 $_.FullName)  $($_.Name)"
}
# The publish job checks this on Linux with `sha256sum --check`, which would read CRLF line
# endings as part of each filename. Write LF explicitly.
[IO.File]::WriteAllText(
    (Join-Path $release 'SHA256SUMS'),
    (($sums -join "`n") + "`n"),
    [Text.UTF8Encoding]::new($false))
Write-Host "Packaged $archiveName ($((Get-Item -LiteralPath $archive).Length) bytes) and $(@($sums).Count) release files."
