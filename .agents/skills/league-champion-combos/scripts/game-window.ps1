# Reports whether the League game is really on screen. -Restore minimizes and restores it once first.
param([switch]$Restore)
Add-Type @'
using System; using System.Text; using System.Collections.Generic; using System.Runtime.InteropServices;
public static class Win {
  public struct Rect { public int l, t, r, b; }
  delegate bool Callback(IntPtr h, IntPtr p);
  [DllImport("user32.dll")] static extern bool EnumWindows(Callback c, IntPtr p);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out Rect r);
  [DllImport("user32.dll")] static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern int GetWindowLong(IntPtr h, int i);
  [DllImport("user32.dll")] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern short GetAsyncKeyState(int k);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  public static string Title(IntPtr h) { var s = new StringBuilder(200); GetWindowText(h, s, 200); return s.ToString(); }
  public static Rect Bounds(IntPtr h) { Rect r; GetWindowRect(h, out r); return r; }
  public static string Held() {
    var held = new List<string>();
    foreach (int k in new[] { 0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5, 0x5B, 0x5C }) if ((GetAsyncKeyState(k) & 0x8000) != 0) held.Add(k.ToString("X"));
    return string.Join(",", held);
  }
  // Always-on-top windows with a title, such as overlays that can break exclusive fullscreen.
  public static List<string> Overlays() {
    var found = new List<string>();
    EnumWindows((h, p) => {
      var r = Bounds(h); var title = Title(h);
      if (title.Length > 0 && IsWindowVisible(h) && !IsIconic(h) && (GetWindowLong(h, -20) & 8) != 0 && r.r - r.l > 50 && r.b - r.t > 50)
        found.Add(title + " (" + r.l + "," + r.t + ")-(" + r.r + "," + r.b + ")");
      return true;
    }, IntPtr.Zero);
    return found;
  }
}
'@
[void][Win]::SetProcessDPIAware()
$game = Get-Process 'League of Legends' -ErrorAction SilentlyContinue | Select-Object -First 1
if ($Restore -and $game) {
  [void][Win]::ShowWindow($game.MainWindowHandle, 6); Start-Sleep 2
  [void][Win]::ShowWindow($game.MainWindowHandle, 9); [void][Win]::SetForegroundWindow($game.MainWindowHandle); Start-Sleep 10
}
"foreground: $([Win]::Title([Win]::GetForegroundWindow()))"
"modifiers held: [$([Win]::Held())]"
"always on top: $(([Win]::Overlays() | Where-Object { $_ -notlike 'League of Legends (TM)*' }) -join '; ')"
if (-not $game) { 'game: not running'; exit }
$r = [Win]::Bounds($game.MainWindowHandle)
"game window: $($r.r - $r.l)x$($r.b - $r.t)"
$exe = $game.Path
$root = if ($exe) { Split-Path (Split-Path $exe) } else { 'C:\Riot Games\League of Legends' }
$log = Get-ChildItem (Join-Path $root 'Logs\GameLogs') -Recurse -Filter '*r3dlog.txt' | Sort-Object LastWriteTime | Select-Object -Last 1
if ($log) {
  $count = { @(Select-String -Path $log.FullName -Pattern 'DXGI_ERROR').Count }
  $before = & $count; Start-Sleep 2; $after = & $count
  "graphics errors: $after total, $($after - $before) in the last 2s"
}
