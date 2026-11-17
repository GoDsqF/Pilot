# Collapsed sidebar reveals on hover at the left edge. Moves the real cursor, then puts it back.
param(
    [string]$Page    = "https://en.wikipedia.org/wiki/Web_browser",
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\m4h",
    [string]$Frames  = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\frames.log"
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
$env:PILOT_FRAME_LOG = $Frames
$saved = New-Object W+POINT
[W]::GetCursorPos([ref]$saved) | Out-Null

Start-Pilot @("--url=$Page", "--pilot-profile=$Profile") $Out 9
try {
    Move-Cursor 700 400
    Press @($VK.CTRL, 0x53);  Step "1-collapsed" 600
    Move-Cursor 2 400;        Step "2-peek" 500
    Move-Cursor 120 300;      Step "3-over-sidebar" 800
    Move-Cursor 700 400;      Step "4-grace" 120
    Step "5-hidden" 700
    Move-Cursor 2 400;        Step "6-peek-again" 500
    Move-Cursor 120 140
    Press @($VK.CTRL, 0x53);  Step "7-pinned-open" 600
    Move-Cursor 700 400
    Press @($VK.CTRL, 0x53);  Step "8-collapsed" 600
    Press @($VK.CTRL, 0x53);  Step "9-expanded" 600
} catch { Write-Host "STOPPED: $_" }
[W]::SetCursorPos($saved.X, $saved.Y) | Out-Null
Stop-Pilot
