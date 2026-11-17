# Page input check: typing, <select> popup, wheel, Ctrl+S, hover overlay.
# Moves the real cursor and clicks inside Pilot's page, then puts the cursor back.
param(
    [string]$Page    = "$(([uri](Split-Path (Split-Path $PSScriptRoot))).AbsoluteUri)/scripts/tests/pages/osr-test.html",
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\osr",
    [string]$Frames  = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\frames.log"
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
Remove-Item -Force $Frames -ErrorAction SilentlyContinue
$env:PILOT_FRAME_LOG = $Frames
$saved = New-Object W+POINT
[W]::GetCursorPos([ref]$saved) | Out-Null

Start-Pilot @("--url=$Page", "--pilot-profile=$Profile") $Out 6
try {
    Step "1-start" 0
    Click 400 50;                          Start-Sleep -Milliseconds 300
    Type-Text "Hello OSR ";                Start-Sleep -Milliseconds 200
    Press @(0x48); Press @(0x49);          Step "2-typed" 500
    Press @($VK.TAB);                      Start-Sleep -Milliseconds 200
    Press @($VK.ALT, $VK.DOWN);            Step "3-select-popup" 700
    Press @($VK.DOWN); Press @($VK.ENTER); Step "4-selected" 500
    Wheel 700 500 5;                       Step "5-scrolled" 700
    Move-Cursor 700 400
    Press @($VK.CTRL, 0x53);               Step "6-collapsed" 600
    Move-Cursor 2 400;                     Step "7-overlay" 500
    Move-Cursor 700 400;                   Step "8-hidden" 800
    Press @($VK.CTRL, 0x53);               Step "9-expanded" 600
} catch { Write-Host "STOPPED: $_" }
[W]::SetCursorPos($saved.X, $saved.Y) | Out-Null
Stop-Pilot
