# Which tab closes after a download (PilotDownloadHandler, PageState::loaded). Local server (WSL:
# python3 -m http.server 8765 --bind 127.0.0.1 in scripts/tests/pages).
# 1) A single-page site (pushState) downloads a file in its own tab: the tab stays. CEF resets
#    Browser::has_document on same-document navigations, so it used to close such tabs (patreon).
# 2) A new blank tab opened just for a file (second launch with the file address, the session tab
#    is restored next to it): it closes once the file is done.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-download-tab",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\download-tab"
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Use-Offscreen
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
New-Item -ItemType Directory "$Profile\dl", (Split-Path $Out) -ErrorAction SilentlyContinue | Out-Null
$file = "$PSScriptRoot\pages\dl-test.bin"
$bytes = New-Object byte[] (2MB); (New-Object Random 1).NextBytes($bytes); [IO.File]::WriteAllBytes($file, $bytes)
$folder = "$Profile\dl" -replace '\\', '\\'
"{ `"download_folder`": `"$folder`" }" | Set-Content -Encoding UTF8 "$Profile\settings.json"
try {
    Start-Pilot @("--pilot-profile=$Profile", "--url=http://127.0.0.1:8765/dl-spa-test.html", "--no-proxy-server") $Out 6 "$Out-1.log"
    Stop-Pilot
    Start-Pilot @("--pilot-profile=$Profile", "--url=http://127.0.0.1:8765/dl-test.bin", "--no-proxy-server") $Out 6 "$Out-2.log"
    Stop-Pilot
} catch { Write-Host "STOPPED: $_" }
Remove-Item $file -ErrorAction SilentlyContinue
Remove-Item Env:PILOT_TEST_INPUT, Env:PILOT_TEST_OFFSCREEN -ErrorAction SilentlyContinue
$first = Get-Content -Encoding UTF8 "$Out-1.log" | Select-String "download:|closing"
$second = Get-Content -Encoding UTF8 "$Out-2.log" | Select-String "download:|closing"
"--- 1 (SPA tab):"; $first
"--- 2 (blank tab):"; $second
# Closing the window closes the remaining tab too ("tab 0: closing" at the end of each run).
$ok1 = @($first -match "download: \S+ .*Готово").Count -eq 1 -and @($first -match "closing").Count -eq 1
$ok2 = @($second -match "tab 1: closing").Count -eq 1
"SPA tab kept: $ok1; blank tab closed: $ok2"
