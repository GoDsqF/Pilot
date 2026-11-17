# Backlog item 9: page frames while Windows runs its modal move loop (dragging the window).
# Enters the loop with WM_SYSCOMMAND SC_MOVE (keyboard move, ~2 s, Esc puts the window back);
# the system may move the cursor there, it is put back afterwards.
param(
    [string]$Page    = "$(([uri](Split-Path (Split-Path $PSScriptRoot))).AbsoluteUri)/scripts/tests/pages/video-test.html",
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\modal",
    [int]$Load       = 5,
    # Arrow presses inside the loop: VK_LEFT moves the window toward the left monitor.
    [int]$Steps      = 0
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
$env:PILOT_FRAME_LOG = "$Out-frames.log"
$now = { [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds() * 1000 }
$saved = New-Object W+POINT
[W]::GetCursorPos([ref]$saved) | Out-Null
$marks = @()
try {
    Start-Pilot @("--url=$Page", "--pilot-profile=$Profile", "--autoplay-policy=no-user-gesture-required", "--mute-audio") $Out $Load "$Out.log"
    $h = (Get-PilotProcess).MainWindowHandle
    Start-Sleep -Seconds 1
    $marks += "enter $(& $now)"
    [W]::PostMessage($h, 0x0112, [IntPtr]0xF010, [IntPtr]::Zero) | Out-Null
    Start-Sleep -Milliseconds 300
    for ($i = 0; $i -lt $Steps; $i++) {
        [W]::PostMessage($h, 0x0100, [IntPtr]0x25, [IntPtr]1) | Out-Null
        if ($i % 8 -eq 0) { Start-Sleep -Milliseconds 15 }
    }
    Start-Sleep -Milliseconds 1700
    $r = New-Object W+RECT; [W]::GetWindowRect($h, [ref]$r) | Out-Null
    Write-Host ("window in the loop: left={0} top={1}" -f $r.L, $r.T)
    $marks += "leave $(& $now)"
    [W]::PostMessage($h, 0x0100, [IntPtr]0x1B, [IntPtr]1) | Out-Null
    Start-Sleep -Milliseconds 1500
    $marks += "end $(& $now)"
} catch { Write-Host "STOPPED: $_" }
[W]::SetCursorPos($saved.X, $saved.Y) | Out-Null
Stop-Pilot
$marks | Set-Content "$Out-marks.log"
