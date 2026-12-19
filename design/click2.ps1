param(
  [Parameter(Mandatory)][string]$ProcessName,
  [Parameter(Mandatory)][int]$X,
  [Parameter(Mandatory)][int]$Y
)
Add-Type -TypeDefinition @"
using System;using System.Runtime.InteropServices;
public class Win32Input2 {
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint flags, int dx, int dy, uint data, IntPtr extra);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("kernel32.dll")] public static extern uint GetCurrentThreadId();
  [DllImport("user32.dll")] public static extern bool AttachThreadInput(uint a, uint b, bool attach);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int n);
  public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }
  public const uint LEFTDOWN=0x02, LEFTUP=0x04;
}
"@
$p = Get-Process -Name $ProcessName -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $p) { throw "进程未找到" }
$h = $p.MainWindowHandle
$fg = [Win32Input2]::GetForegroundWindow()
$fgPid = 0; $fgThread = [Win32Input2]::GetWindowThreadProcessId($fg, [ref]$fgPid)
$myThread = [Win32Input2]::GetCurrentThreadId()
[Win32Input2]::AttachThreadInput($fgThread, $myThread, $true) | Out-Null
[Win32Input2]::ShowWindow($h, 9) | Out-Null
[Win32Input2]::SetForegroundWindow($h) | Out-Null
[Win32Input2]::AttachThreadInput($fgThread, $myThread, $false) | Out-Null
Start-Sleep -Milliseconds 400
$rect = New-Object Win32Input2+RECT
[Win32Input2]::GetWindowRect($h, [ref]$rect) | Out-Null
$sx = $rect.Left + $X; $sy = $rect.Top + $Y
[Win32Input2]::SetCursorPos($sx, $sy) | Out-Null
Start-Sleep -Milliseconds 200
[Win32Input2]::mouse_event([Win32Input2]::LEFTDOWN,0,0,0,[IntPtr]::Zero)
[Win32Input2]::mouse_event([Win32Input2]::LEFTUP,0,0,0,[IntPtr]::Zero)
"clicked $($p.ProcessName) at ($sx,$sy) window=($($rect.Left),$($rect.Top))"
