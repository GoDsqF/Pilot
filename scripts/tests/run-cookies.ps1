# Cookies export (cookies.rs, tab menu "Экспорт cookies сайта…"): a page sets two cookies
# (one for the session, one for a day), the tab menu exports them into PILOT_TEST_SAVE_TO (the
# Windows "Save as" dialog is skipped off-screen). Local server (WSL: python3 -m http.server 8765 --bind 127.0.0.1 in
# scripts/tests/pages). Off-screen, posted input only.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-cookies",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\cookies",
    # The tab row and the menu item, DIP; empty — screenshots only, to find them.
    [int]$TabX = 120, [int]$TabY = 80, [int]$ItemY = 158
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Use-Offscreen
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
New-Item -ItemType Directory $Profile, (Split-Path $Out) -ErrorAction SilentlyContinue | Out-Null
$file = "$Profile\exported.txt"
# Off-screen the Windows "Save as" dialog would still show up on screen: Pilot takes this path instead.
$env:PILOT_TEST_SAVE_TO = $file
try {
    Start-Pilot @("--pilot-profile=$Profile", "--url=http://127.0.0.1:8765/cookie-test.html", "--no-proxy-server") $Out 6 "$Out.log"
    Step "1-page" 0
    if ($TabY -eq 0) { throw "no -TabY: see 1-page.png" }
    $s = Get-PilotScale
    $x = [int]($TabX * $s); $y = [int]($TabY * $s)
    $l = [IntPtr](($y -shl 16) -bor ($x -band 0xFFFF))
    $h = (Get-PilotProcess).MainWindowHandle
    [W]::PostMessage($h, 0x0200, [IntPtr]::Zero, $l) | Out-Null; Start-Sleep -Milliseconds 150
    [W]::PostMessage($h, 0x0204, [IntPtr]2, $l) | Out-Null   # WM_RBUTTONDOWN
    [W]::PostMessage($h, 0x0205, [IntPtr]::Zero, $l) | Out-Null
    Step "2-menu" 600
    if ($ItemY -eq 0) { throw "no -ItemY: see 2-menu.png" }
    $iy = [int]($ItemY * $s)
    Post-Move ($x + [int](30 * $s)) $iy; Start-Sleep -Milliseconds 200; Post-Click ($x + [int](30 * $s)) $iy
    Step "3-saved" 1500
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
Remove-Item Env:PILOT_TEST_INPUT, Env:PILOT_TEST_OFFSCREEN, Env:PILOT_TEST_SAVE_TO -ErrorAction SilentlyContinue
Get-Content -Encoding UTF8 "$Out.log" -ErrorAction SilentlyContinue | Select-String "cookies:"
if (Test-Path $file) {
    $text = Get-Content -Raw -Encoding UTF8 $file
    $text
    $session = $text -match "(?m)^127\.0\.0\.1\tFALSE\t/\tFALSE\t0\tpilot_session\tabc123$"
    $long = $text -match "(?m)^127\.0\.0\.1\tFALSE\t/\tFALSE\t\d{10}\tpilot_long\txyz$"
    "session cookie: $session; dated cookie: $long"
} else { "no file" }
