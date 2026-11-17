# Address bar: click on the address pill at the top opens the full URL for editing (selected).
# Then Escape, right click on a tab (context menu). Posted input only.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-address",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\address",
    [string]$Url     = "https://example.com/some/path?x=1"
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Add-Type 'using System; using System.Runtime.InteropServices; public static class Client { [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; } [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r); }' -ErrorAction SilentlyContinue
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
Add-Type 'using System; using System.Runtime.InteropServices; public static class Sync { [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr h, uint m, IntPtr w, IntPtr l); }' -ErrorAction SilentlyContinue
# Synchronous move+down+up: posted ones get a WM_MOUSELEAVE in between (the real cursor is elsewhere).
function Send-Click([int]$x, [int]$y, [int]$down = 0x0201, [int]$up = 0x0202, [int]$flag = 1) {
    $h = (Get-PilotProcess).MainWindowHandle
    $l = [IntPtr](($y -shl 16) -bor ($x -band 0xFFFF))
    [Sync]::SendMessage($h, 0x0200, [IntPtr]::Zero, $l) | Out-Null
    [Sync]::SendMessage($h, $down, [IntPtr]$flag, $l) | Out-Null
    [Sync]::SendMessage($h, $up, [IntPtr]::Zero, $l) | Out-Null
}
function Post-RightClick([int]$x, [int]$y) {
    $h = (Get-PilotProcess).MainWindowHandle
    $l = [IntPtr](($y -shl 16) -bor ($x -band 0xFFFF))
    [W]::PostMessage($h, 0x0200, [IntPtr]::Zero, $l) | Out-Null
    [W]::PostMessage($h, 0x0204, [IntPtr]2, $l) | Out-Null
    [W]::PostMessage($h, 0x0205, [IntPtr]::Zero, $l) | Out-Null
}
$env:PILOT_TEST_INPUT = "1"
try {
    Start-Pilot @("--pilot-profile=$Profile", "--url=$Url") $Out 6 "$Out.log"
    $s = Get-PilotScale
    $r = New-Object Client+RECT
    [Client]::GetClientRect((Get-PilotProcess).MainWindowHandle, [ref]$r) | Out-Null
    $cx = [int]($r.R / 2); $cy = [int](14 * $s)
    Send-Click $cx $cy
    Write-Host ("click done {0:HH:mm:ss.fff}" -f (Get-Date))
    Step "1-address" 600
    Write-Host ("shot done {0:HH:mm:ss.fff}" -f (Get-Date))
    Post-Key 0x1B
    Step "2-escape" 400
    # First tab row in the sidebar (DIP 87).
    Send-Click ([int](120 * $s)) ([int](87 * $s)) 0x0204 0x0205 2
    Step "3-tab-menu" 600
    Post-Key 0x1B
    # Right click on the page.
    Send-Click ([int](700 * $s)) ([int](300 * $s)) 0x0204 0x0205 2
    Step "4-page-menu" 800
    Post-Key 0x1B
    Start-Sleep -Milliseconds 300
    # Right click on the link ("Learn more" on example.com: 774x778 px in the window shot).
    Send-Click 774 778 0x0204 0x0205 2
    Step "5-link-menu" 800
    # "Open link in a new tab" (first item: 875x614 in the window shot) — the title changes.
    Send-Click 875 614
    Step "6-link-opened" 4000
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
Remove-Item Env:PILOT_TEST_INPUT
