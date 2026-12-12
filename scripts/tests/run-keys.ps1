# Keyboard events reach pages with KeyboardEvent.code (platform_win.rs native_key_code): sites
# that bind shortcuts by code (Foundry VTT: Space pauses the game) did nothing when it was empty.
# Posts Space, A and Arrow Up with real scan codes in lParam; the page lists each keydown's code
# in its title. Server: WSL python3 scripts/tests/serve.py. Off-screen.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-keys",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\keys"
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Add-Type 'using System; using System.Runtime.InteropServices; public static class Scan { [DllImport("user32.dll")] public static extern uint MapVirtualKeyW(uint code, uint type); }' -ErrorAction SilentlyContinue
Use-Offscreen
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
New-Item -ItemType Directory $Profile, (Split-Path $Out) -ErrorAction SilentlyContinue | Out-Null

# Like Post-Key, but lParam carries the scan code (bits 16-23) and the extended-key bit (24),
# as in a real WM_KEYDOWN.
function Post-ScanKey([int]$vk, [bool]$extended = $false) {
    $h = (Get-PilotProcess).MainWindowHandle   # the module's $script:hwnd is not visible here
    $scan = [int][Scan]::MapVirtualKeyW([uint32]$vk, 0)
    $l = 1 -bor ($scan -shl 16)
    if ($extended) { $l = $l -bor (1 -shl 24) }
    [W]::PostMessage($h, 0x0100, [IntPtr]$vk, [IntPtr]$l) | Out-Null
    [W]::PostMessage($h, 0x0101, [IntPtr]$vk, [IntPtr]($l -bor 0xC0000000)) | Out-Null
}

$expected = "keys: Space KeyA ArrowUp"
$result = "FAIL"
try {
    Start-Pilot @("--pilot-profile=$Profile", "--url=http://127.0.0.1:8765/keys-test.html", "--no-proxy-server") $Out 7 "$Out.log"
    $s = Get-PilotScale
    Post-Click ([int](700 * $s)) ([int](400 * $s)); Start-Sleep -Milliseconds 300   # keyboard to the page
    Post-ScanKey 0x20; Start-Sleep -Milliseconds 150           # Space
    Post-ScanKey 0x41; Start-Sleep -Milliseconds 150           # A
    Post-ScanKey 0x26 $true                                    # Arrow Up (extended)
    Step "1-keys" 800
    $title = (Get-PilotProcess).MainWindowTitle
    if ($title -like "*$expected*") { $result = "OK" } else { Write-Host "expected '$expected'" }
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
Remove-Item Env:PILOT_TEST_INPUT, Env:PILOT_TEST_OFFSCREEN -ErrorAction SilentlyContinue
Get-Content -Encoding UTF8 "$Out.log" -ErrorAction SilentlyContinue | Select-String "PANIC"
Write-Host $result
