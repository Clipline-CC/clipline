param(
  [string]$TargetTriple = "x86_64-pc-windows-msvc"
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version 2.0

$repoRoot = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot ".."))
$stagedExe = Join-Path $repoRoot "apps\clipline-app\bin\clipline-plugin-host-$TargetTriple.exe"
$overlayConf = Join-Path $repoRoot "apps\clipline-app\tauri.plugin-host.conf.json"

if (-not (Test-Path -LiteralPath $overlayConf -PathType Leaf)) {
  throw "Missing Tauri plugin-host overlay config: $overlayConf"
}
$item = Get-Item -LiteralPath $stagedExe -Force -ErrorAction Stop
if (
  $item.PSIsContainer -or
  (($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0)
) {
  throw "Staged plugin-host must be a regular unlinked file: $stagedExe"
}
if ($item.Length -le 0) {
  throw "Staged plugin-host executable is empty: $stagedExe"
}

# Smoke-test the staged binary: it must emit a valid protocol_version=1 Hello line and exit cleanly on EOF.
$psi = New-Object System.Diagnostics.ProcessStartInfo
$psi.FileName = $stagedExe
$psi.UseShellExecute = $false
$psi.RedirectStandardInput = $true
$psi.RedirectStandardOutput = $true
$psi.RedirectStandardError = $true
$psi.CreateNoWindow = $true

$proc = [System.Diagnostics.Process]::Start($psi)
try {
  # Bound the Hello read too: a worker that stays alive without writing must
  # fail the smoke test in seconds, not hang until the CI job timeout.
  $helloTask = $proc.StandardOutput.ReadLineAsync()
  if (-not $helloTask.Wait(5000)) {
    $proc.Kill()
    throw "Staged plugin-host emitted no Hello line within 5s"
  }
  $helloLine = $helloTask.Result
  $proc.StandardInput.Close()
  if (-not $proc.WaitForExit(5000)) {
    $proc.Kill()
    throw "Staged plugin-host did not exit cleanly within 5s"
  }
  if ($proc.ExitCode -ne 0) {
    $stderr = $proc.StandardError.ReadToEnd()
    throw "Staged plugin-host exited with code $($proc.ExitCode): $stderr"
  }
  if ([string]::IsNullOrWhiteSpace($helloLine)) {
    throw "Staged plugin-host emitted no Hello line"
  }
  $hello = $helloLine | ConvertFrom-Json
  if ([string]$hello.type -cne "hello" -or [int]$hello.payload.protocol_version -ne 1) {
    throw "Unexpected Hello frame from staged plugin-host: $helloLine"
  }
} finally {
  $proc.Dispose()
}

Write-Host ("Verified staged plugin-host at {0} ({1:N0} bytes)" -f $stagedExe, $item.Length)
