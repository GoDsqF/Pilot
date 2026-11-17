# Backlog item 9: while the window is being moved, Chromium keeps the layout. A maximized window
# enters the move loop (WM_SYSCOMMAND SC_MOVE), gets smaller inside it (as when a maximized window is
# dragged off), then its size comes back and the loop ends (Esc). The frame log's lw (layout width)
# must not change in the loop. The system may move the cursor; it is put back afterwards.
param(
    [string]$Page    = "$(([uri](Split-Path (Split-Path $PSScriptRoot))).AbsoluteUri)/scripts/tests/pages/layout-test.html",
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\movehold",
    [switch]$EndSmall
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Add-Type 'using System; using System.Runtime.InteropServices; public static class Wm { [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags); }' -ErrorAction SilentlyContinue
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
$env:PILOT_FRAME_LOG = "$Out-frames.log"
$now = { [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds() * 1000 }
$saved = New-Object W+POINT
[W]::GetCursorPos([ref]$saved) | Out-Null
$marks = @()
try {
    Start-Pilot @("--url=$Page", "--pilot-profile=$Profile") $Out 5 "$Out.log"
    $h = (Get-PilotProcess).MainWindowHandle
    [W]::PostMessage($h, 0x0112, [IntPtr]0xF030, [IntPtr]::Zero) | Out-Null
    Start-Sleep -Milliseconds 1500
    $r = New-Object W+RECT; [W]::GetWindowRect($h, [ref]$r) | Out-Null
    Step "1-maximized" 0
    $marks += "enter $(& $now)"
    [W]::PostMessage($h, 0x0112, [IntPtr]0xF010, [IntPtr]::Zero) | Out-Null
    Start-Sleep -Milliseconds 400
    [Wm]::SetWindowPos($h, [IntPtr]::Zero, 300, 200, 1300, 850, 0x0004 -bor 0x0010) | Out-Null
    Start-Sleep -Milliseconds 800
    Step "2-moving-small" 0
    if (-not $EndSmall) {
        [Wm]::SetWindowPos($h, [IntPtr]::Zero, $r.L, $r.T, $r.R - $r.L, $r.B - $r.T, 0x0004 -bor 0x0010) | Out-Null
        Start-Sleep -Milliseconds 600
    }
    $marks += "leave $(& $now)"
    [W]::PostMessage($h, 0x0100, [IntPtr]0x0D, [IntPtr]1) | Out-Null
    Start-Sleep -Milliseconds 1500
    Step "3-released" 0
    $marks += "end $(& $now)"
} catch { Write-Host "STOPPED: $_" }
[W]::SetCursorPos($saved.X, $saved.Y) | Out-Null
Stop-Pilot
$marks | Set-Content "$Out-marks.log"
