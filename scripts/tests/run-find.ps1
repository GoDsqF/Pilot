# Find in page (ui.rs find_bar, shell.rs find): F3 opens the bar (Ctrl+F needs real modifiers),
# digits are typed by posted keys (same in any layout), Enter / Shift+Enter step, Esc closes.
# The journal shows "find: tab N active/count in X ms" — when Chromium finished counting.
# Server: WSL python3 -m http.server 8765 --bind 127.0.0.1 in scripts/tests/pages. Off-screen.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-find",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\find",
    [int]$Paragraphs = 20000
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Use-Offscreen
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
New-Item -ItemType Directory $Profile, (Split-Path $Out) -ErrorAction SilentlyContinue | Out-Null
try {
    Start-Pilot @("--pilot-profile=$Profile", "--url=http://127.0.0.1:8765/find-test.html?n=$Paragraphs", "--no-proxy-server") $Out 7 "$Out.log"
    $s = Get-PilotScale
    Post-Click ([int](700 * $s)) ([int](400 * $s)); Start-Sleep -Milliseconds 300   # keyboard to the page
    Post-Key 0x72; Step "1-open" 500                          # F3: bar opens
    Post-Key 0x34; Start-Sleep -Milliseconds 150; Post-Key 0x32   # "42"
    Step "2-typed" 1500
    Post-Key 0x0D; Post-Key 0x0D; Step "3-enter-twice" 800    # 3/N
    Post-Key 0x1B; Step "4-closed" 500                        # Esc
    Post-Key 0x72; Step "5-reopened" 1500                     # F3 again: same text, found again
    # Reopened text is selected: typing replaces it. 4+ characters — Chromium searches at once
    # (shorter ones it delays by 400 ms itself, find_request_manager.cc kDelayMs).
    foreach ($k in 0x31, 0x30, 0x30, 0x30, 0x31) { Post-Key $k; Start-Sleep -Milliseconds 120 }
    Step "6-replaced" 1500                                    # "10001"
    foreach ($k in 0x39, 0x39) { Post-Key $k; Start-Sleep -Milliseconds 120 }
    Step "7-not-found" 1000                                   # "1000199" — nothing, 0/0 in red
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
Remove-Item Env:PILOT_TEST_INPUT, Env:PILOT_TEST_OFFSCREEN -ErrorAction SilentlyContinue
Get-Content -Encoding UTF8 "$Out.log" -ErrorAction SilentlyContinue | Select-String "find:|PANIC"
