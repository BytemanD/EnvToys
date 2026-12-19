param(
  [Parameter(Mandatory)][string]$OutPath,
  [string]$ExePath = "",
  [string]$ProcessName = "",
  [int]$WaitSeconds = 12,
  [switch]$NoLaunch
)

Add-Type -AssemblyName System.Drawing

Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public class Win32Capture {
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, int flags);
  public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }
}
"@

$proc = $null
if ($ExePath -ne "") {
  $proc = Start-Process -FilePath $ExePath -PassThru
} elseif ($ProcessName -ne "") {
  $proc = Get-Process -Name $ProcessName -ErrorAction SilentlyContinue | Select-Object -First 1
}

$deadline = (Get-Date).AddSeconds($WaitSeconds)
$p = $null
while ((Get-Date) -lt $deadline) {
  if ($proc) { Start-Sleep -Milliseconds 800; $p = Get-Process -Id $proc.Id -ErrorAction SilentlyContinue }
  else { $p = Get-Process -Name $ProcessName -ErrorAction SilentlyContinue | Select-Object -First 1 }
  if ($p -and $p.MainWindowHandle -ne [IntPtr]::Zero) { break }
  Start-Sleep -Milliseconds 500
}
if (-not $p) { throw "未找到目标窗口" }

$h = $p.MainWindowHandle
$rect = New-Object Win32Capture+RECT
[Win32Capture]::GetWindowRect($h, [ref]$rect) | Out-Null
$w = $rect.Right - $rect.Left
$hgt = $rect.Bottom - $rect.Top
if ($w -le 0 -or $hgt -le 0) { throw "窗口区域无效" }

$bmp = New-Object System.Drawing.Bitmap($w, $hgt)
$g = [System.Drawing.Graphics]::FromImage($bmp)
$hdc = $g.GetHdc()
[Win32Capture]::PrintWindow($h, $hdc, 2) | Out-Null
$g.ReleaseHdc($hdc)
$g.Dispose()

$bmp.Save($OutPath, [System.Drawing.Imaging.ImageFormat]::Png)
$bmp.Dispose()
"saved $OutPath | title=$($p.MainWindowTitle) | pid=$($p.Id) | ${w}x${hgt}"
