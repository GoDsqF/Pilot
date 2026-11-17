# M4-OSR step 3: tooltips, screen info, fullscreen video. Input is posted to Pilot's window only
# (no real cursor/keyboard), so it runs while the PC is in use. -Fullscreen briefly covers the screen.
param(
    [string]$Page    = "$(([uri](Split-Path (Split-Path $PSScriptRoot))).AbsoluteUri)/scripts/tests/pages/step3-test.html",
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\step3",
    [switch]$Fullscreen
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
Add-Type -AssemblyName System.Windows.Forms

try {
    Start-Pilot @("--url=$Page", "--pilot-profile=$Profile") $Out 6 "$Out.log"
    Step "1-start" 0
    # Page starts at 268,8 DIP (sidebar + margin); #tip is near its top left.
    $s = Get-PilotScale
    $px = { param($v) [int]($v * $s) }
    Post-Move (& $px 330) (& $px 50)
    Start-Sleep -Milliseconds 100
    Post-Move (& $px 334) (& $px 52)
    Step "2-tooltip" 1200
    Post-Move (& $px 900) (& $px 600)
    Step "3-no-tooltip" 400
    if ($Fullscreen) {
        Post-Click (& $px 700) (& $px 220)
        Step "4-fullscreen" 1500
        Post-Key 0x1B
        Step "5-windowed" 1500
    }
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
