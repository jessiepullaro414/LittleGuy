# Idle CPU and memory of a Little Guy build, against a scratch data folder.
# Usage: tools\perf\measure.ps1 -Exe target\release\little-guy.exe -Home_ <empty folder>
# Refuses to run while any copy of Little Guy is running (it would drive that copy).
param(
    [Parameter(Mandatory)] [string] $Exe,
    [Parameter(Mandatory)] [string] $Home_
)
Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @"
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Text;
public static class LV {
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(string c, string n);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowExW(IntPtr p, IntPtr a, string c, string n);
  [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr SendMessageW(IntPtr h, uint m, IntPtr w, string l);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr c);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint f);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  public static string Rect(IntPtr h) { RECT r; GetWindowRect(h, out r); return r.L+","+r.T+" "+(r.R-r.L)+"x"+(r.B-r.T); }
  public static void Shot(IntPtr h, string path) {
    RECT r; GetWindowRect(h, out r);
    using (var bmp = new Bitmap(r.R - r.L, r.B - r.T, PixelFormat.Format32bppArgb)) {
      using (var g = Graphics.FromImage(bmp)) { IntPtr dc = g.GetHdc(); PrintWindow(h, dc, 2); g.ReleaseHdc(dc); }
      bmp.Save(path, ImageFormat.Png);
    }
  }
}
"@ -ErrorAction SilentlyContinue

[LV]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null
$env:LITTLEGUY_HOME = $Home_
$env:LITTLEGUY_PACKS = (Resolve-Path (Join-Path $PSScriptRoot '..\..\packs')).Path
if (Get-Process little-guy -ErrorAction SilentlyContinue) { throw "Another Little Guy is running; refusing." }
$t0 = Get-Date
$p = Start-Process -FilePath $Exe -PassThru
$p.WaitForInputIdle(10000) | Out-Null
Start-Sleep -Seconds 2
"startup to idle: {0:N0} ms (includes 2 s wait)" -f ((Get-Date) - $t0).TotalMilliseconds
$sprite = [LV]::FindWindowW("LittleGuySprite", [NullString]::Value)
Start-Sleep -Seconds 20
function Sample([string]$label, [int]$secs) {
  $p.Refresh(); $c0 = $p.TotalProcessorTime.TotalMilliseconds
  Start-Sleep -Seconds $secs
  $p.Refresh(); $c1 = $p.TotalProcessorTime.TotalMilliseconds
  $cores = [Environment]::ProcessorCount
  "{0}: CPU {1:N3}% of one core ({2:N4}% of machine) over {3}s; working set {4:N1} MB; private {5:N1} MB; handles {6}; threads {7}" -f $label, (100*($c1-$c0)/($secs*1000)), (100*($c1-$c0)/($secs*1000*$cores)), $secs, ($p.WorkingSet64/1MB), ($p.PrivateMemorySize64/1MB), $p.HandleCount, $p.Threads.Count
}
Sample "idle, bubble closed" 60
[LV]::PostMessageW($sprite, 0x8001, [IntPtr]::Zero, [IntPtr]0x400) | Out-Null
Start-Sleep -Seconds 3
Sample "idle, bubble open" 30
[LV]::PostMessageW($sprite, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
if (-not $p.WaitForExit(5000)) { "did not exit"; Stop-Process -Id $p.Id -Force } else { "exit code " + $p.ExitCode }
