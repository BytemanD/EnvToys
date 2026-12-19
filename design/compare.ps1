param(
  [string]$Left = "D:\Code\EnvToys\design\reference\arke-main.png",
  [string]$Right = "D:\Code\EnvToys\design\shots\envtoys-final-pip.png",
  [string]$Out = "D:\Code\EnvToys\design\shots\compare-main.png"
)
Add-Type -AssemblyName System.Drawing

function Load($path) { [System.Drawing.Bitmap]::FromFile($path) }
$a = Load $Left
$b = Load $Right

$H = 620
$aw = [int]($a.Width * ($H / $a.Height))
$bw = [int]($b.Width * ($H / $b.Height))
$gap = 24
$labelH = 40
$W = $aw + $gap + $bw
$canvas = [System.Drawing.Bitmap]::new($W, $H + $labelH)
$g = [System.Drawing.Graphics]::FromImage($canvas)
$g.Clear([System.Drawing.Color]::FromArgb(21,21,22))
$g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic

$font = New-Object System.Drawing.Font("Segoe UI", 13, [System.Drawing.FontStyle]::Bold)
$brush = [System.Drawing.Brushes]::White
$g.DrawString("Arke 0.14.0 实测参考", $font, $brush, 10, 8)
$g.DrawString("EnvToys 实测界面", $font, $brush, $aw + $gap + 10, 8)

$g.DrawImage($a, 0, $labelH, $aw, $H)
$g.DrawImage($b, $aw + $gap, $labelH, $bw, $H)

$g.Dispose(); $a.Dispose(); $b.Dispose()
$canvas.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png)
$canvas.Dispose()
"saved $Out ($W x $($canvas.Height))"
