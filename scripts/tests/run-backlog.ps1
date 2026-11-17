# Backlog items 1, 2, 11: middle click unpins a pinned tab, "new tab" row on top and new tabs
# at the top, site icons survive a restart. Posted input only (works while the PC is in use).
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\backlog"
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
New-Item -ItemType Directory $Profile | Out-Null
@'
{ "version": 1, "active": 0, "tabs": [
  { "url": "https://duckduckgo.com/", "title": "DuckDuckGo", "pin": { "url": "https://duckduckgo.com/", "title": "DuckDuckGo" } },
  { "url": "https://www.wikipedia.org/", "title": "Wikipedia" },
  { "url": "https://github.com/", "title": "GitHub" } ] }
'@ | Set-Content -Encoding UTF8 "$Profile\session.json"

function Post-MiddleClick([int]$x, [int]$y) {
    $h = (Get-PilotProcess).MainWindowHandle
    $l = [IntPtr](($y -shl 16) -bor ($x -band 0xFFFF))
    [W]::PostMessage($h, 0x0200, [IntPtr]::Zero, $l) | Out-Null
    [W]::PostMessage($h, 0x0207, [IntPtr]0x10, $l) | Out-Null
    [W]::PostMessage($h, 0x0208, [IntPtr]::Zero, $l) | Out-Null
}

# Sidebar rows in DIP: "new tab" on top, then pinned, divider, the rest.
$NewTabY = 47
$RowY    = @(87, 133, 169)
$X = 120

Write-Host "--- run 1: visit every tab so icons get saved"
try {
    Start-Pilot @("--pilot-profile=$Profile") $Out 8 "$Out.log"
    $s = Get-PilotScale
    $px = { param($v) [int]($v * $s) }
    Step "1-start" 0
    if ($RowY[1]) {
        Post-Click (& $px $X) (& $px $RowY[1]); Step "2-second" 5000
        Post-Click (& $px $X) (& $px $RowY[2]); Step "3-third" 5000
        Post-MiddleClick (& $px $X) (& $px $RowY[0]); Step "4-unpinned" 1000
        Post-Click (& $px $X) (& $px $NewTabY); Step "5-launcher" 800
    }
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
Get-Content -Encoding UTF8 "$Profile\session.json"
Get-ChildItem "$Profile\Favicons" -ErrorAction SilentlyContinue | Format-Table Name, Length

Write-Host "--- run 2: icons right after restart, a new tab goes on top"
try {
    Start-Pilot @("--url=https://example.com/", "--pilot-profile=$Profile") $Out 4
    Step "6-restored" 0
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
