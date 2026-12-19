param(
  [Parameter(Mandatory)][string]$Image,
  [Parameter(Mandatory)][int]$X,
  [Parameter(Mandatory)][int]$Y
)
Add-Type -AssemblyName System.Drawing
$bmp = [System.Drawing.Bitmap]::FromFile($Image)
$px = $bmp.GetPixel($X, $Y)
$bmp.Dispose()
"$Image @($X,$Y) = #$($px.R.ToString('X2'))$($px.G.ToString('X2'))$($px.B.ToString('X2'))  rgb($($px.R),$($px.G),$($px.B))"
