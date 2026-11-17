# Backlog item 9: page stalls when the window moves to another monitor. A video plays; the window
# goes to the other monitor and back (SetWindowPlacement, no input). -Maximize: the window is
# maximized first and moves maximized (as with Win+Shift+arrow). The frame log shows when each new
# page frame was first drawn. The window briefly shows on both monitors.
param(
    [string]$Page    = "$(([uri](Split-Path (Split-Path $PSScriptRoot))).AbsoluteUri)/scripts/tests/pages/video-test.html",
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\monitor",
    # Left edge of a point on the other monitor, screen pixels.
    [int]$OtherX     = -2360,
    [int]$Load       = 5,
    [switch]$Maximize
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class Wp {
  [StructLayout(LayoutKind.Sequential)] public struct PLACEMENT { public int length, flags, showCmd; public int minX, minY, maxX, maxY; public int l, t, r, b; }
  [DllImport("user32.dll")] public static extern bool GetWindowPlacement(IntPtr h, ref PLACEMENT p);
  [DllImport("user32.dll")] public static extern bool SetWindowPlacement(IntPtr h, ref PLACEMENT p);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
}
"@ -ErrorAction SilentlyContinue
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
$env:PILOT_FRAME_LOG = "$Out-frames.log"
$now = { [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds() * 1000 }
$marks = @()
function Move-Placement([IntPtr]$h, [int]$dx) {
    $w = New-Object W+RECT; [W]::GetWindowRect($h, [ref]$w) | Out-Null
    # Maximized: to the same place on the other monitor, still maximized (as Win+Shift+arrow).
    [Wp]::SetWindowPos($h, [IntPtr]::Zero, $w.L + $dx, $w.T, 0, 0, 0x0001 -bor 0x0004 -bor 0x0010) | Out-Null
    $p = New-Object Wp+PLACEMENT; $p.length = [Runtime.InteropServices.Marshal]::SizeOf($p)
    [Wp]::GetWindowPlacement($h, [ref]$p) | Out-Null
    $p.l += $dx; $p.r += $dx
    [Wp]::SetWindowPlacement($h, [ref]$p) | Out-Null
}
try {
    Start-Pilot @("--url=$Page", "--pilot-profile=$Profile", "--autoplay-policy=no-user-gesture-required", "--mute-audio") $Out $Load "$Out.log"
    $h = (Get-PilotProcess).MainWindowHandle
    if ($Maximize) {
        [W]::PostMessage($h, 0x0112, [IntPtr]0xF030, [IntPtr]::Zero) | Out-Null
        Start-Sleep -Milliseconds 1500
    }
    $r = New-Object W+RECT; [W]::GetWindowRect($h, [ref]$r) | Out-Null
    # The other monitor is one screen width to the left.
    $dx = if ($Maximize) { -2560 } else { $OtherX - $r.L }
    Start-Sleep -Seconds 2
    $marks += "away $(& $now)"
    Move-Placement $h $dx
    Start-Sleep -Seconds 3
    $o = New-Object W+RECT; [W]::GetWindowRect($h, [ref]$o) | Out-Null
    Write-Host ("window: left {0} -> {1}, width {2}" -f $r.L, $o.L, ($o.R - $o.L))
    Step "1-other" 0
    $marks += "back $(& $now)"
    Move-Placement $h (-$dx)
    Start-Sleep -Seconds 3
    Step "2-back" 0
    $marks += "end $(& $now)"
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
$marks | Set-Content "$Out-marks.log"
