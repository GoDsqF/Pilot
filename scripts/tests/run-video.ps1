# Fullscreen video transition: the video flies from its place to the screen and back. Input is
# posted to Pilot's window only (no real cursor/keyboard); the window briefly covers the screen.
param(
    [string]$Page    = "$(([uri](Split-Path (Split-Path $PSScriptRoot))).AbsoluteUri)/scripts/tests/pages/video-test.html",
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\video",
    # Transitions this many times slower, to catch more frames.
    [double]$Slow    = 1,
    [int]$Load       = 6,
    # A real site (YouTube): click the page to give it the keyboard, then F, not a click on the player.
    [switch]$KeyF,
    # Maximize the window first (WM_SYSCOMMAND SC_MAXIMIZE).
    [switch]$Maximize,
    [int]$After      = 0
)
$env:PILOT_SLOW_MOTION = "$Slow"
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue

try {
    Start-Pilot @("--url=$Page", "--pilot-profile=$Profile") $Out $Load "$Out.log"
    if ($Maximize) {
        [W]::PostMessage((Get-PilotProcess).MainWindowHandle, 0x0112, [IntPtr]0xF030, [IntPtr]::Zero) | Out-Null
        Start-Sleep -Milliseconds (1500 * $Slow)
    }
    Step "1-start" 0
    # Page starts at 268,8 DIP; the player is at 120,90 inside it.
    $s = Get-PilotScale
    $px = { param($v) [int]($v * $s) }
    $frames = [int](4 * $Slow) + $After
    if ($KeyF) {
        Post-Click (& $px 600) (& $px 300)
        Start-Sleep -Milliseconds 500
        Post-Key 0x46
    } else {
        Post-Click (& $px 600) (& $px 300)
    }
    for ($i = 1; $i -le $frames; $i++) { Step ("2-enter-{0:d2}" -f $i) 30 }
    Step "4-fullscreen" 1500
    Post-Key 0x1B
    for ($i = 1; $i -le $frames; $i++) { Step ("5-exit-{0:d2}" -f $i) 30 }
    Step "7-windowed" 1500
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
