# Favorite tiles + pinned rows (ui.rs favorites_grid) + real popups (engine.rs adopt_popup): a click opens a popup tab
# that keeps window.opener, posts to it and closes itself. Posted input only (hands-off).
# Server: WSL python3 -m http.server 8765 --bind 127.0.0.1 in scripts/tests/pages.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-popup",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\popup",
    [string]$Page    = "http://127.0.0.1:8765/popup-test.html"
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Use-Offscreen
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
New-Item -ItemType Directory $Profile -ErrorAction SilentlyContinue | Out-Null
# Five sleeping favorites in rows set by the user (Pin.row on the 3rd and 4th: 2+1+2) and two pinned rows.
$favorites = "https://duckduckgo.com/", "https://github.com/", "https://www.youtube.com/", "https://en.wikipedia.org/", "https://news.ycombinator.com/"
$pinned = "https://gitlab.com/", "https://www.rust-lang.org/"
# A tab below the opener: closing the popup must return to the opener, not to this neighbour.
$rowStarts = "https://www.youtube.com/", "https://en.wikipedia.org/"
$tabs = @($favorites | ForEach-Object { @{ url = $_; title = $_; pin = @{ url = $_; title = $_; favorite = $true; row = $rowStarts -contains $_ } } }) +
    @($pinned | ForEach-Object { @{ url = $_; title = $_; pin = @{ url = $_; title = $_ } } }) +
    @(@{ url = $Page; title = "popup" }, @{ url = "about:blank"; title = "neighbour" })
$session = @{ version = 1; tabs = $tabs; active = $tabs.Count - 2 } | ConvertTo-Json -Depth 5
[IO.File]::WriteAllText("$Profile\session.json", $session)
$env:PILOT_TEST_INPUT = "1"
try {
    Start-Pilot @("--pilot-profile=$Profile", "--no-proxy-server") $Out 8 "$Out.log"
    Step "1-tiles" 0
    $s = Get-PilotScale
    $x = [int](900 * $s); $y = [int](400 * $s)
    Post-Move $x $y; Start-Sleep -Milliseconds 200; Post-Click $x $y
    Step "2-popup-open" 1000
    Step "3-popup-closed" 3000
    $title = (Get-PilotProcess).MainWindowTitle
    if ($title -like "popup: got*") { Write-Host "OK: back on the opener" } else { Write-Host "FAIL: active tab after close is '$title'" }
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
Remove-Item Env:PILOT_TEST_INPUT, Env:PILOT_TEST_OFFSCREEN -ErrorAction SilentlyContinue
Select-String -Path "$Out.log" -Pattern "popup|opener" | Select-Object -Last 10 | ForEach-Object { $_.Line }
