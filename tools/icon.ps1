# One small, original tray icon. Generated locally for the Windows resource compiler.
Add-Type -AssemblyName System.Drawing
$path=Join-Path $PSScriptRoot '..\apps\desktop\icons\icon.ico'
$bitmap=[Drawing.Bitmap]::new(64,64)
$graphics=[Drawing.Graphics]::FromImage($bitmap)
$graphics.SmoothingMode='AntiAlias'
$pen=[Drawing.Pen]::new([Drawing.Color]::White,5)
$brush=[Drawing.SolidBrush]::new([Drawing.Color]::FromArgb(91,22,158))
$points=[Drawing.Point[]]@([Drawing.Point]::new(32,1),[Drawing.Point]::new(60,17),[Drawing.Point]::new(60,47),[Drawing.Point]::new(32,63),[Drawing.Point]::new(4,47),[Drawing.Point]::new(4,17))
$graphics.FillPolygon($brush,$points)
$graphics.DrawArc($pen,17,17,30,30,45,270)
$icon=[Drawing.Icon]::FromHandle($bitmap.GetHicon())
$file=[IO.File]::Create($path)
try {$icon.Save($file)} finally {$file.Dispose();$graphics.Dispose();$pen.Dispose();$brush.Dispose();$icon.Dispose();$bitmap.Dispose()}