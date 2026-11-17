# "Копировать изображение" (engine.rs copy_image: DownloadImage → egui copy_image): right click on a
# 160×100 PNG (left half red, right half blue), the menu item, then the clipboard must hold that picture.
# The user's clipboard text is put back afterwards. Off-screen.
# Server: WSL python3 -m http.server 8765 --bind 127.0.0.1 in scripts/tests/pages.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-copy-image",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\copy-image",
    # Window point on the image, the menu item under it (offset) — DIP.
    [int]$ImageX = 500, [int]$ImageY = 220, [int]$ItemDy = 45
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Use-Offscreen
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
New-Item -ItemType Directory $Profile, (Split-Path $Out) -ErrorAction SilentlyContinue | Out-Null
$saved = [Windows.Forms.Clipboard]::GetText()
[Windows.Forms.Clipboard]::SetText("before")
try {
    Start-Pilot @("--pilot-profile=$Profile", "--url=http://127.0.0.1:8765/image-test.html", "--no-proxy-server") $Out 6 "$Out.log"
    $s = Get-PilotScale
    $h = (Get-PilotProcess).MainWindowHandle
    function Px([int]$v) { [int]($v * $s) }
    $l = [IntPtr](((Px $ImageY) -shl 16) -bor ((Px $ImageX) -band 0xFFFF))
    [W]::PostMessage($h, 0x0200, [IntPtr]::Zero, $l) | Out-Null; Start-Sleep -Milliseconds 150
    [W]::PostMessage($h, 0x0204, [IntPtr]2, $l) | Out-Null
    [W]::PostMessage($h, 0x0205, [IntPtr]::Zero, $l) | Out-Null
    Step "1-menu" 700
    if ($ItemDy -eq 0) { throw "no -ItemDy: see 1-menu.png" }
    $x = Px ($ImageX + 40); $y = Px ($ImageY + $ItemDy)
    Post-Move $x $y; Start-Sleep -Milliseconds 200; Post-Click $x $y
    Step "2-copied" 1500
    $image = [Windows.Forms.Clipboard]::GetImage()
    if (-not $image) { Write-Host "FAIL: no image in the clipboard" }
    else {
        $b = New-Object Drawing.Bitmap $image
        $left = $b.GetPixel(20, 50); $right = $b.GetPixel(140, 50)
        "image {0}x{1}, left {2},{3},{4}, right {5},{6},{7}" -f $b.Width, $b.Height, $left.R, $left.G, $left.B, $right.R, $right.G, $right.B
        if ($b.Width -eq 160 -and $b.Height -eq 100 -and $left.R -gt 180 -and $right.B -gt 180) { Write-Host "OK: the picture is in the clipboard" }
        else { Write-Host "FAIL: wrong picture" }
    }
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
if ($saved) { [Windows.Forms.Clipboard]::SetText($saved) } else { [Windows.Forms.Clipboard]::Clear() }
Remove-Item Env:PILOT_TEST_INPUT, Env:PILOT_TEST_OFFSCREEN -ErrorAction SilentlyContinue
