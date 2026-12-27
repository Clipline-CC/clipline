param([Parameter(Mandatory)][string]$Plan, [string]$Label, [Parameter(Mandatory)][string]$Log, [int]$Gap = 2500)
# Plan lines: delay_ms | action | arg1 | arg2
# A delay counts from the start of the line before it, or from the release of a key held for more than 100 ms.
# actions: key <vk-hex|name> <hold_ms>, kd <vk>, ku <vk>, move <x> <y>, lclick, rclick, ldown, lup, rdown, rup, wait <ms>
Add-Type @"
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading;
public static class Runner {
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern uint SendInput(uint n, INPUT[] inputs, int size);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] static extern int GetWindowText(IntPtr h, System.Text.StringBuilder s, int n);
  // The game can end or lose focus mid-test. Never type into another window.
  static bool GameFocused() {
    var title = new System.Text.StringBuilder(100); GetWindowText(GetForegroundWindow(), title, 100);
    return title.ToString() == "League of Legends (TM) Client";
  }
  [StructLayout(LayoutKind.Sequential)] public struct MOUSEINPUT { public int dx, dy; public uint mouseData, dwFlags, time; public IntPtr dwExtraInfo; }
  [StructLayout(LayoutKind.Sequential)] public struct KEYBDINPUT { public ushort wVk, wScan; public uint dwFlags, time; public IntPtr dwExtraInfo; }
  [StructLayout(LayoutKind.Explicit)] public struct INPUTUNION { [FieldOffset(0)] public MOUSEINPUT mi; [FieldOffset(0)] public KEYBDINPUT ki; }
  [StructLayout(LayoutKind.Sequential)] public struct INPUT { public uint type; public INPUTUNION u; }
  public static void Key(ushort vk, bool up) {
    INPUT[] a = new INPUT[1]; a[0].type = 1; a[0].u.ki.wVk = vk; a[0].u.ki.wScan = (ushort)MapVirtualKey(vk, 0);
    a[0].u.ki.dwFlags = up ? 2u : 0u; SendInput(1, a, Marshal.SizeOf(typeof(INPUT)));
  }
  [DllImport("user32.dll")] public static extern uint MapVirtualKey(uint code, uint mapType);
  public static void Mouse(uint flags) {
    INPUT[] a = new INPUT[1]; a[0].type = 0; a[0].u.mi.dwFlags = flags; SendInput(1, a, Marshal.SizeOf(typeof(INPUT)));
  }
  public static string Run(string planText, string logPath, string label) {
    var sb = new System.Text.StringBuilder();
    var sw = Stopwatch.StartNew();
    double nextAt = 0;
    var held = new HashSet<ushort>();
    foreach (var raw in planText.Split('\n')) {
      var line = raw.Trim(); if (line.Length == 0 || line.StartsWith("#")) continue;
      var p = line.Split('|');
      for (int i = 0; i < p.Length; i++) p[i] = p[i].Trim();
      int delay = int.Parse(p[0]);
      nextAt += delay;
      WaitUntil(sw, nextAt);
      if (!GameFocused()) { sb.AppendLine("STOPPED\t\t" + label + "\tthe game is not focused"); break; }
      string act = p[1];
      long wall = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
      double at = sw.Elapsed.TotalMilliseconds;
      string detail = p.Length > 2 ? string.Join(" ", p, 2, p.Length - 2) : "";
      if (act == "key") {
        ushort vk = ParseVk(p[2]); int hold = p.Length > 3 ? int.Parse(p[3]) : 40;
        // Count from the real press, or a late key goes up again at once and Clipline can't see it.
        double up = Math.Max(nextAt, at) + hold;
        Key(vk, false); WaitUntil(sw, up); Key(vk, true);
        if (hold > 100) nextAt = up;
        detail += " hold=" + hold;
      } else if (act == "kd") { held.Add(ParseVk(p[2])); Key(ParseVk(p[2]), false); }
      else if (act == "ku") { held.Remove(ParseVk(p[2])); Key(ParseVk(p[2]), true); }
      else if (act == "move") { SetCursorPos(int.Parse(p[2]), int.Parse(p[3])); }
      else if (act == "lclick") { Mouse(2u); Thread.Sleep(30); Mouse(4u); }
      else if (act == "rclick") { Mouse(8u); Thread.Sleep(30); Mouse(16u); }
      else if (act == "ldown") { Mouse(2u); }
      else if (act == "lup") { Mouse(4u); }
      else if (act == "rdown") { Mouse(8u); }
      else if (act == "rup") { Mouse(16u); }
      else if (act == "wait") { }
      else { detail += " UNKNOWN"; }
      string outLine = wall + "\t" + DateTimeOffset.UtcNow.ToString("HH:mm:ss.fff") + "\t" + label + "\t" + act + "\t" + detail + "\t+off=" + at.ToString("F1") + "ms";
      sb.AppendLine(outLine);
    }
    foreach (var vk in held) Key(vk, true);
    File.AppendAllText(logPath, sb.ToString());
    return sb.ToString();
  }
  static ushort ParseVk(string s) {
    switch (s.ToUpperInvariant()) {
      case "Q": return 0x51; case "W": return 0x57; case "E": return 0x45; case "R": return 0x52;
      case "D": return 0x44; case "F": return 0x46; case "CTRL": return 0xA2; case "SHIFT": return 0xA0;
      case "ALT": return 0xA4; case "ESC": return 0x1B; case "ENTER": return 0x0D; case "SPACE": return 0x20;
      default: return Convert.ToUInt16(s, 16);
    }
  }
  static void WaitUntil(Stopwatch sw, double ms) {
    while (true) {
      double left = ms - sw.Elapsed.TotalMilliseconds;
      if (left <= 0) return;
      if (left > 20) Thread.Sleep((int)(left - 10));
      else if (left > 2) Thread.Sleep(1);
      else Thread.SpinWait(200);
    }
  }
}
"@
[Runner]::SetProcessDPIAware() | Out-Null
$text = Get-Content -Raw $Plan
if ($text -notmatch '(?m)^\[') {
  if (-not $Label) { throw 'A single plan needs -Label.' }
  return [Runner]::Run($text, $Log, $Label)
}
# A batch: "[reset]" runs before every test, "[A x5]" repeats a test and logs it as A1 to A5,
# and "[B x3 noreset]" skips the reset.
$sections = [regex]::Split($text, '(?m)^(?=\[)') | Where-Object { $_ -match '^\[' } | ForEach-Object {
  $head, $body = $_ -split '\r?\n', 2
  if ($head -notmatch '^\[(?<name>[\w-]+)(?: x(?<count>\d+))?(?<skip> noreset)?\]\s*$') { throw "Bad section: $head" }
  # Not $Matches.count, which is the size of the table when the group is missing.
  $count = $Matches['count']
  [pscustomobject]@{ Name = $Matches['name']; Count = $(if ($count) { [int]$count } else { 1 }); Skip = [bool]$Matches['skip']; Body = $body }
}
$reset = ($sections | Where-Object Name -eq 'reset').Body
# Stop on any error, such as a log that can't be written, instead of playing on.
$ErrorActionPreference = 'Stop'
$clock = [Diagnostics.Stopwatch]::StartNew()
foreach ($test in $sections | Where-Object Name -ne 'reset') {
  foreach ($n in 1..$test.Count) {
    $steps = @()
    if ($reset -and -not $test.Skip) { $steps += , @($reset, 'reset') }
    $steps += , @($test.Body, "$($test.Name)$n")
    foreach ($step in $steps) {
      try {
        $result = [Runner]::Run($step[0], $Log, $step[1])
      } catch {
        throw "Failed at $($step[1]) during $($test.Name)$n`: $($_.Exception.Message)"
      }
      if ($result -match '(?m)^STOPPED\t') { return "STOPPED at $($step[1]): the game is not focused" }
    }
    Start-Sleep -Milliseconds $Gap
  }
}
"done: $(($sections | Where-Object Name -ne 'reset' | Measure-Object Count -Sum).Sum) runs in $([int]$clock.Elapsed.TotalSeconds)s"
