# Exercises scripts/package-ffmpeg-runtime.ps1 offline with a tiny fake upstream build:
# Prepare stages exactly the pinned files and lists the PE files, and refuses tampered or
# unsafe input; Package refuses PE files without the reviewed signature.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
$workspace = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))
$script = Join-Path $workspace 'scripts/package-ffmpeg-runtime.ps1'
$root = Join-Path $workspace "target/ffmpeg-runtime-test-$([Guid]::NewGuid().ToString('N'))"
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

function New-FakeUpstream([string]$Directory, [hashtable]$Override = @{}) {
    New-Item -ItemType Directory -Path $Directory -Force | Out-Null
    $contents = [ordered]@{
        'LICENSE.txt' = [Text.Encoding]::ASCII.GetBytes('GNU LESSER GENERAL PUBLIC LICENSE (test)')
        'bin/ffmpeg.exe' = [byte[]](0x4D, 0x5A) + [byte[]]::new(254)
    }
    $archive = Join-Path $Directory 'upstream.zip'
    $zip = [IO.Compression.ZipFile]::Open($archive, [IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($name in $contents.Keys) {
            $entry = $zip.CreateEntry("fake-root/$name")
            $stream = $entry.Open()
            try { $stream.Write($contents[$name], 0, $contents[$name].Length) } finally { $stream.Dispose() }
        }
    } finally {
        $zip.Dispose()
    }
    $sha = { param($bytes) ([BitConverter]::ToString([Security.Cryptography.SHA256]::HashData($bytes)) -replace '-').ToLowerInvariant() }
    $upstream = [ordered]@{
        schema_version = 1
        provider = 'test/provider'
        release_tag = 'test-tag'
        archive_name = 'upstream.zip'
        archive_url = 'https://example.invalid/upstream.zip'
        archive_sha256 = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
        archive_size = (Get-Item -LiteralPath $archive).Length
        archive_root = 'fake-root'
        version_line = 'ffmpeg version test'
        builds_repository = 'https://example.invalid/builds'
        builds_commit = '0' * 40
        ffmpeg_repository = 'https://example.invalid/ffmpeg'
        ffmpeg_commit = '1' * 40
        files = @(
            [ordered]@{ archive_path = 'LICENSE.txt'; staged_name = 'LICENSE.txt'; size = $contents['LICENSE.txt'].Length; sha256 = & $sha $contents['LICENSE.txt'] }
            [ordered]@{ archive_path = 'bin/ffmpeg.exe'; staged_name = 'ffmpeg.exe'; size = $contents['bin/ffmpeg.exe'].Length; sha256 = & $sha $contents['bin/ffmpeg.exe'] }
        )
    }
    foreach ($key in $Override.Keys) { & $Override[$key] $upstream }
    $json = Join-Path $Directory 'ffmpeg-upstream.json'
    $upstream | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $json -Encoding utf8NoBOM
    @{ Archive = $archive; Json = $json }
}

try {
    $fake = New-FakeUpstream (Join-Path $root 'good')
    $out = Join-Path $root 'good-out'
    & $script -Phase Prepare -Tag 'ffmpeg-runtime-1' -OutputDirectory $out -UpstreamManifest $fake.Json -ArchivePath $fake.Archive
    $staged = @(Get-ChildItem -LiteralPath (Join-Path $out 'stage') -Recurse -File | ForEach-Object { $_.FullName.Substring($out.Length + 1).Replace('\', '/') } | Sort-Object)
    if (($staged -join ',') -cne 'stage/fake-root/bin/ffmpeg.exe,stage/fake-root/LICENSE.txt') { throw "Unexpected staged files: $($staged -join ',')" }
    $signList = @(Get-Content -LiteralPath (Join-Path $out 'sign-list.txt'))
    if ($signList.Count -ne 1 -or -not $signList[0].EndsWith('ffmpeg.exe')) { throw "Unexpected sign list: $($signList -join ',')" }
    Write-Host 'ok - prepare stages pinned files and lists PE files to sign'

    Assert-Throws {
        & $script -Phase Package -Tag 'ffmpeg-runtime-1' -OutputDirectory $out -UpstreamManifest $fake.Json -SkipSources
    } 'not validly signed' 'package refuses an unsigned PE'

    Assert-Throws {
        & $script -Phase Prepare -Tag 'ffmpeg-runtime-1' -OutputDirectory $out -UpstreamManifest $fake.Json -ArchivePath $fake.Archive
    } 'already exists' 'prepare refuses to reuse a stage directory'

    $tampered = New-FakeUpstream (Join-Path $root 'tampered') @{ hash = { param($u) $u.files[1].sha256 = 'f' * 64 } }
    Assert-Throws {
        & $script -Phase Prepare -Tag 'ffmpeg-runtime-1' -OutputDirectory (Join-Path $root 'tampered-out') -UpstreamManifest $tampered.Json -ArchivePath $tampered.Archive
    } 'SHA-256 mismatch' 'prepare refuses a file that differs from its pin'

    $badArchive = New-FakeUpstream (Join-Path $root 'bad-archive') @{ size = { param($u) $u.archive_size = 1 } }
    Assert-Throws {
        & $script -Phase Prepare -Tag 'ffmpeg-runtime-1' -OutputDirectory (Join-Path $root 'bad-archive-out') -UpstreamManifest $badArchive.Json -ArchivePath $badArchive.Archive
    } 'size mismatch' 'prepare refuses an archive that differs from its pin'

    $unsafe = New-FakeUpstream (Join-Path $root 'unsafe') @{ path = { param($u) $u.files[0].archive_path = '../LICENSE.txt' } }
    Assert-Throws {
        & $script -Phase Prepare -Tag 'ffmpeg-runtime-1' -OutputDirectory (Join-Path $root 'unsafe-out') -UpstreamManifest $unsafe.Json -ArchivePath $unsafe.Archive
    } 'Unsafe upstream path' 'prepare refuses path traversal'

    Assert-Throws {
        & $script -Phase Prepare -Tag 'v1.0.0' -OutputDirectory (Join-Path $root 'bad-tag') -UpstreamManifest $fake.Json -ArchivePath $fake.Archive
    } 'ffmpeg-runtime' 'only ffmpeg-runtime-<n> tags are accepted'
} finally {
    Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue
}
