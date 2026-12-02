param(
  [string]$Profile = "plugin-host",
  [string]$TargetTriple = "x86_64-pc-windows-msvc"
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version 2.0

$repoRoot = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot ".."))
$targetRoot = if (-not [string]::IsNullOrWhiteSpace($env:CARGO_TARGET_DIR)) {
  [System.IO.Path]::GetFullPath($env:CARGO_TARGET_DIR)
} else {
  Join-Path $repoRoot "target"
}

Push-Location $repoRoot
try {
  & cargo build --profile $Profile -p clipline-plugin-host
  if ($LASTEXITCODE -ne 0) {
    throw "cargo build --profile $Profile -p clipline-plugin-host failed with exit code $LASTEXITCODE"
  }
} finally {
  Pop-Location
}

$sourceExe = Join-Path (Join-Path $targetRoot $Profile) "clipline-plugin-host.exe"
if (-not (Test-Path -LiteralPath $sourceExe -PathType Leaf)) {
  throw "Built worker executable not found at $sourceExe"
}

$binDir = Join-Path $repoRoot "apps\clipline-app\bin"
New-Item -ItemType Directory -Path $binDir -Force | Out-Null
$stagedExe = Join-Path $binDir "clipline-plugin-host-$TargetTriple.exe"
Copy-Item -LiteralPath $sourceExe -Destination $stagedExe -Force

$sizeBytes = (Get-Item -LiteralPath $stagedExe).Length
Write-Host ("Staged clipline-plugin-host at {0} ({1:N0} bytes / {2:F2} MiB)" -f $stagedExe, $sizeBytes, ($sizeBytes / 1MB))
