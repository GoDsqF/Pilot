# Spaces (as in Arc): a session with two spaces, switching by the dots at the bottom of the sidebar,
# moving a tab, the session written back. Off screen, posted clicks only.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-spaces",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\spaces"
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
$ErrorActionPreference = "Stop"
$pages = "$(([uri](Split-Path (Split-Path $PSScriptRoot))).AbsoluteUri)/scripts/tests/pages"
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Profile | Out-Null
@"
{ "version": 1, "active": 1, "space": 0,
  "spaces": [ { "name": "Работа", "color": 1, "active": 1 }, { "name": "Дом", "color": 2, "active": 3 } ],
  "tabs": [
    { "url": "$pages/tabs-test.html", "title": "Tabs test", "pin": { "url": "$pages/tabs-test.html", "title": "Tabs test", "favorite": true } },
    { "url": "$pages/osr-test.html", "title": "OSR test" },
    { "url": "$pages/sound-test.html", "title": "sound" },
    { "url": "$pages/find-test.html", "title": "find test", "space": 1 },
    { "url": "https://example.com/spaces-test", "title": "asleep", "space": 1 }
  ] }
"@ | Set-Content -Encoding UTF8 "$Profile\session.json"

function Expect([string]$what, [string]$title) {
    $process = Get-PilotProcess
    $process.Refresh()
    $ok = $process.MainWindowTitle -eq $title
    Write-Host ("{0} {1}: window title '{2}'" -f $(if ($ok) { "PASS" } else { "FAIL" }), $what, $process.MainWindowTitle)
    if (-not $ok) { $script:failed = $true }
}

$failed = $false
Use-Offscreen
Start-Pilot @("--pilot-profile=$Profile") $Out 6 "$Out.log"
try {
    $scale = Get-PilotScale
    $r = New-Object W+RECT; [W]::GetWindowRect((Get-PilotProcess).MainWindowHandle, [ref]$r) | Out-Null
    $height = $r.B - $r.T
    # Bottom row of the sidebar (10 pt padding, 34 pt row); the strip of dots is centred between
    # the archive button (34 pt) and the downloads and settings buttons (2 x 38 pt).
    $y = [int]($height - (10 + 17) * $scale)
    $left = 10 + 34 + 4; $right = 260 - 10 - 2 * 38
    $center = ($left + $right) / 2
    # Dot $i of $n spaces; the "+" comes right after the last one.
    $dot = { param($i, $n = 2) [int](($center - ($n * 18 + 26) / 2 + 18 * $i + 9) * $scale) }
    Step "1-work" 1500
    Expect "space 1, its remembered tab" "OSR test"
    Post-Click (& $dot 1) $y; Step "2-home" 1500
    Expect "switching to space 2 keeps its remembered tab asleep" "Pilot"
    Post-Click (& $dot 0) $y; Step "3-work-again" 1000
    Expect "back to space 1, same tab" "OSR test"
    # "+" after the dots: a new space, empty, its name in an edit field over the tab list.
    Post-Click ([int](($center - (2 * 18 + 26) / 2 + 2 * 18 + 4 + 13) * $scale)) $y; Step "4-new-space" 800
    Expect "an empty new space" "Pilot"
    Post-Key 0x1B; Step "5-name-kept" 500
    # The header of the space (above its tabs): a click opens its menu.
    $header = [int]((28 + 2 + 44 + 8 + 13) * $scale)
    Post-Click ([int](80 * $scale)) $header; Step "6-space-menu" 600
    Post-Key 0x1B; Start-Sleep -Milliseconds 300
    # Delete "Дом" (second press confirms): its tab goes to the archive, the next space opens.
    Post-Click (& $dot 1 3) $y; Start-Sleep -Milliseconds 800
    Post-Click ([int](80 * $scale)) $header; Step "7-home-menu" 600
    Post-Click ([int](90 * $scale)) ([int]($header + 87 * $scale)); Step "8-delete-armed" 700
    Post-Click ([int](90 * $scale)) ([int]($header + 87 * $scale)); Step "9-deleted" 1000
    Expect "after deleting, the next space (empty)" "Pilot"
} catch { Write-Host "STOPPED: $_"; $failed = $true }
Stop-Pilot
$session = Get-Content -Raw -Encoding UTF8 "$Profile\session.json" | ConvertFrom-Json
$names = ($session.spaces | ForEach-Object { $_.name }) -join ","
$homeTab = $session.tabs | Where-Object { $_.url -like "*find-test*" }
# Only web addresses go to the archive (the sleeping tab of "Дом"); a file page just closes.
$archived = (Get-Content -Raw -Encoding UTF8 "$Profile\archive.json") -like "*example.com/spaces-test*"
$ok = $names -eq "Работа,Пространство 3" -and $session.spaces[1].color -eq 3 -and -not $homeTab -and [int]$session.space -eq 1 -and $archived
Write-Host ("{0} session: {1} spaces, current {2}, deleted space's tab gone: {3}, in the archive: {4}" -f $(if ($ok) { "PASS" } else { "FAIL" }), @($session.spaces).Count, [int]$session.space, (-not $homeTab), $archived)
if (-not $ok) { $failed = $true }
Remove-Item Env:PILOT_TEST_OFFSCREEN, Env:PILOT_TEST_INPUT -ErrorAction SilentlyContinue
if ($failed) { Write-Host "FAILED"; exit 1 } else { Write-Host "ALL PASS" }
