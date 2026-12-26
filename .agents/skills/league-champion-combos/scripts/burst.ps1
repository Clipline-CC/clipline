# Captures the ability bar while a plan runs, for checking timings during the game.
# Writes one contact sheet: five frames per row, left to right, each labeled with ms since the start.
param([Parameter(Mandatory)][string]$Out, [int]$DurationMs = 4000, [int]$IntervalMs = 100,
  # Ability bar of a 1920x1080 game at the default HUD scale.
  [int]$X = 772, [int]$Y = 981, [int]$W = 285, [int]$H = 66)
Add-Type -AssemblyName System.Drawing
Add-Type 'using System.Runtime.InteropServices; public static class Dpi { [DllImport("user32.dll")] public static extern bool SetProcessDPIAware(); }'
[void][Dpi]::SetProcessDPIAware()
$frames = New-Object System.Collections.ArrayList
$size = New-Object System.Drawing.Size $W, $H
"start $([DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds())"
$clock = [Diagnostics.Stopwatch]::StartNew()
while ($clock.ElapsedMilliseconds -lt $DurationMs) {
  $at = $clock.ElapsedMilliseconds
  $shot = New-Object System.Drawing.Bitmap $W, $H
  $g = [System.Drawing.Graphics]::FromImage($shot); $g.CopyFromScreen($X, $Y, 0, 0, $size); $g.Dispose()
  [void]$frames.Add(@($at, $shot))
  $left = $IntervalMs - ($clock.ElapsedMilliseconds - $at)
  if ($left -gt 0) { Start-Sleep -Milliseconds $left }
}
$row = $H + 16
$sheet = New-Object System.Drawing.Bitmap ($W * 5), ($row * [Math]::Ceiling($frames.Count / 5))
$g = [System.Drawing.Graphics]::FromImage($sheet); $g.Clear([System.Drawing.Color]::Black)
$font = New-Object System.Drawing.Font 'Consolas', 9
for ($i = 0; $i -lt $frames.Count; $i++) {
  $px = ($i % 5) * $W; $py = [Math]::Floor($i / 5) * $row
  $g.DrawString("$($frames[$i][0]) ms", $font, [System.Drawing.Brushes]::White, $px, $py)
  $g.DrawImageUnscaled($frames[$i][1], $px, $py + 16)
}
$g.Dispose(); $sheet.Save($Out); "saved $($frames.Count) frames to $Out"
