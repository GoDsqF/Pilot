# Backlog item 3: sidebar width by dragging its right edge; the width survives a restart.
# REAL mouse (~3 s): posted moves don't work for drags (Windows sends WM_MOUSELEAVE at once,
# the real cursor is elsewhere). Run when the PC is free; the cursor is put back afterwards.
param(
    [string]$Page    = "$(([uri](Split-Path (Split-Path $PSScriptRoot))).AbsoluteUri)/scripts/tests/pages/layout-test.html",
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\width"
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue

$saved = New-Object W+POINT
[W]::GetCursorPos([ref]$saved) | Out-Null

try {
    Start-Pilot @("--url=$Page", "--pilot-profile=$Profile") $Out 6 "$Out.log"
    $s = Get-PilotScale
    $px = { param($v) [int]($v * $s) }
    $y = & $px 400
    Step "1-start" 0
    Move-Cursor (& $px 257) $y; Start-Sleep -Milliseconds 200
    [W]::mouse_event(0x0002, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 50
    foreach ($x in 258..380) { if ($x % 4 -eq 0) { Move-Cursor (& $px $x) $y; Start-Sleep -Milliseconds 8 } }
    Step "2-dragging" 300
    [W]::mouse_event(0x0004, 0, 0, 0, [UIntPtr]::Zero)
    Step "3-released" 1500
} catch { Write-Host "STOPPED: $_" }
[W]::mouse_event(0x0004, 0, 0, 0, [UIntPtr]::Zero)
[W]::SetCursorPos($saved.X, $saved.Y) | Out-Null
Stop-Pilot
Get-Content -Encoding UTF8 "$Profile\session.json" | Select-String "sidebar"

try {
    Start-Pilot @("--pilot-profile=$Profile") $Out 5
    Step "4-restarted" 0
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
