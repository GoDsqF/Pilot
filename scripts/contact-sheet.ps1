# Joins screenshots (e.g. frames of a transition) into one sheet to look at them at once.
param([string]$Pattern, [string]$Out, [int]$Width = 480, [int]$Columns = 4)
Add-Type -AssemblyName System.Drawing
$files = @(Get-ChildItem $Pattern | Sort-Object Name)
if (-not $files) { throw "no files: $Pattern" }
$first = [System.Drawing.Image]::FromFile($files[0].FullName)
$h = [int]($first.Height * $Width / $first.Width); $first.Dispose()
$rows = [math]::Ceiling($files.Count / $Columns)
$sheet = New-Object System.Drawing.Bitmap ($Columns * $Width), ($rows * $h)
$g = [System.Drawing.Graphics]::FromImage($sheet)
$g.Clear([System.Drawing.Color]::FromArgb(60, 60, 60))
$font = New-Object System.Drawing.Font "Segoe UI", 10
for ($i = 0; $i -lt $files.Count; $i++) {
    $img = [System.Drawing.Image]::FromFile($files[$i].FullName)
    $x = ($i % $Columns) * $Width; $y = [math]::Floor($i / $Columns) * $h
    $g.DrawImage($img, $x, $y, $Width, $h)
    $g.DrawString($files[$i].BaseName, $font, [System.Drawing.Brushes]::Red, $x + 4, $y + 4)
    $img.Dispose()
}
$sheet.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png)
$g.Dispose(); $sheet.Dispose()
