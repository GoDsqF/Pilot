# Maximize and restore: the frame glides, the page morphs. Input is
# posted to Pilot's window only (no real cursor/keyboard); the window briefly covers the screen.
param(
    [string]$Page    = "$(([uri](Split-Path (Split-Path $PSScriptRoot))).AbsoluteUri)/scripts/tests/pages/video-test.html",
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\resize",
    # Transitions this many times slower, to catch more frames.
    [double]$Slow    = 1,
    # Seconds to let the page load (a real site needs more than the local test page).
    [int]$Load       = 6,
    # Extra frames after the transition: does the page move by itself afterwards?
    [int]$After      = 0
)
$env:PILOT_SLOW_MOTION = "$Slow"
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue

# WM_SYSCOMMAND SC_MAXIMIZE / SC_RESTORE, as from a double click on the top bar or Win+Up. Clicks
# are unreliable here: the maximized window covers the screen, so the real mouse moves egui's pointer.
function Send-SysCommand([int]$command) {
    [W]::PostMessage((Get-PilotProcess).MainWindowHandle, 0x0112, [IntPtr]$command, [IntPtr]::Zero) | Out-Null
}

try {
    Start-Pilot @("--url=$Page", "--pilot-profile=$Profile") $Out $Load "$Out.log"
    Step "1-start" 0
    $frames = [int](4 * $Slow) + $After
    Send-SysCommand 0xF030
    for ($i = 1; $i -le $frames; $i++) { Step ("2-max-{0:d2}" -f $i) 30 }
    Step "3-maximized" 1500
    Send-SysCommand 0xF120
    for ($i = 1; $i -le $frames; $i++) { Step ("4-restore-{0:d2}" -f $i) 30 }
    Step "5-restored" 1500
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
