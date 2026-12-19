param(
  [Parameter(Mandatory)][string]$ProcessName,
  [Parameter(Mandatory)][int]$X,
  [Parameter(Mandatory)][int]$Y,
  [switch]$Right
)

Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public class Win32Input {
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint flags, int dx, int dy, uint data, IntPtr extra);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }
  public const uint LEFTDOWN = 0x02, LEFTUP = 0x04, RIGHTDOWN = 0x08, RIGHTUP = 0x10;
}
"@

$p = Get-Process -Name $ProcessName -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $p) { throw "进程未找到" }
$h = $p.MainWindowHandle
[Win32Input]::SetForegroundWindow($h) | Out-Null
Start-Sleep -Milliseconds 300

$rect = New-Object Win32Input+RECT
[Win32Input]::GetWindowRect($h, [ref]$rect) | Out-Null
$sx = $rect.Left + $X
$sy = $rect.Top + $Y
[Win32Input]::SetCursorPos($sx, $sy) | Out-Null
Start-Sleep -Milliseconds 200

if ($Right) {
  [Win32Input]::mouse_event([Win32Input]::RIGHTDOWN, 0, 0, 0, [IntPtr]::Zero)
  [Win32Input]::mouse_event([Win32Input]::RIGHTUP, 0, 0, 0, [IntPtr]::Zero)
} else {
  [Win32Input]::mouse_event([Win32Input]::LEFTDOWN, 0, 0, 0, [IntPtr]::Zero)
  [Win32Input]::mouse_event([Win32Input]::LEFTUP, 0, 0, 0, [IntPtr]::Zero)
}
"clicked $($p.ProcessName) at ($sx,$sy) window=($($rect.Left),$($rect.Top))"
