# Settings window (settings.rs, ui.rs settings_panel): does each setting reach the pages?
# Test page settings-test.html on a local server (WSL: python3 -m http.server 8765 --bind 127.0.0.1
# in scripts/tests/pages) puts theme, Do Not Track and devicePixelRatio into the title.
# Run 1 sets dark/DNT/zoom 125 in settings.json; zoom applies from the next start (run 2).
# Run 3 switches back: light, no DNT, 100%. Then the gear opens the panel (screenshot). Posted input only.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-settings",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\settings",
    [string]$Page    = "http://127.0.0.1:8765/settings-test.html",
    # "x,y" (DIP) of "Удалить cookies и данные сайтов" after scrolling: clicked twice, page reloaded.
    [string]$ClearAt = ""
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
New-Item -ItemType Directory $Profile -ErrorAction SilentlyContinue | Out-Null
$env:PILOT_TEST_INPUT = "1"
$pilotArgs = @("--pilot-profile=$Profile", "--url=$Page", "--no-proxy-server")
function Prefs {
    $p = Get-Content "$Profile\cef\Default\Preferences" -Raw | ConvertFrom-Json
    "prefs: cookie_controls_mode={0} dnt={1} default_zoom={2}" -f $p.profile.cookie_controls_mode, $p.enable_do_not_track, ($p.partition.default_zoom_level | ConvertTo-Json -Compress)
}
try {
    '{ "site_theme": "dark", "do_not_track": true, "zoom": 125, "block_third_party_cookies": true }' | Set-Content -Encoding UTF8 "$Profile\settings.json"
    Start-Pilot $pilotArgs $Out 6 "$Out-1.log"
    Write-Host ("scale {0}" -f (Get-PilotScale))
    Step "1-dark" 0
    Stop-Pilot
    Prefs
    Start-Pilot $pilotArgs $Out 6 "$Out-2.log"
    Step "2-zoom125" 0
    Stop-Pilot
    # Also start without last time's tabs: they go to the archive.
    '{ "site_theme": "light", "do_not_track": false, "zoom": 100, "block_third_party_cookies": false, "restore_tabs": false }' | Set-Content -Encoding UTF8 "$Profile\settings.json"
    # Another address: the old tabs' address stays in the archive (opening it would take it out).
    $pilotArgs = @("--pilot-profile=$Profile", "--url=$Page`?second", "--no-proxy-server")
    Start-Pilot $pilotArgs $Out 6 "$Out-3.log"
    Step "3-light" 0
    Stop-Pilot
    Prefs
    Start-Pilot $pilotArgs $Out 6 "$Out-4.log"
    Step "4-zoom100" 0
    Add-Type 'using System; using System.Runtime.InteropServices; public static class Client { [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; } [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r); }' -ErrorAction SilentlyContinue
    $s = Get-PilotScale
    $r = New-Object Client+RECT
    [Client]::GetClientRect((Get-PilotProcess).MainWindowHandle, [ref]$r) | Out-Null
    # Gear: right end of the bottom row of the sidebar (padding 10, row 34).
    Post-Click ([int]((260 - 10 - 17) * $s)) ([int]($r.B - 27 * $s))
    Step "5-panel" 800
    # Wheel over the panel (WM_MOUSEWHEEL: screen coordinates), down to the clear buttons.
    Add-Type 'using System; using System.Runtime.InteropServices; public static class Scr { [StructLayout(LayoutKind.Sequential)] public struct PT { public int X, Y; } [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref PT p); }' -ErrorAction SilentlyContinue
    $pt = New-Object Scr+PT; $pt.X = [int]($r.R / 2); $pt.Y = [int]($r.B / 2)
    [Scr]::ClientToScreen((Get-PilotProcess).MainWindowHandle, [ref]$pt) | Out-Null
    $h = (Get-PilotProcess).MainWindowHandle
    Post-Move ([int]($r.R / 2)) ([int]($r.B / 2))
    for ($i = 0; $i -lt 6; $i++) {
        [W]::PostMessage($h, 0x020A, [IntPtr](-120 -shl 16), [IntPtr](($pt.Y -shl 16) -bor ($pt.X -band 0xFFFF))) | Out-Null
        Start-Sleep -Milliseconds 50
    }
    Step "6-scrolled" 600
    if ($ClearAt) {
        $x, $y = $ClearAt -split ',' | ForEach-Object { [int]([int]$_ * $s) }
        Post-Click $x $y
        Step "7-confirm" 700
        Post-Click $x $y
        Step "8-cleared" 600
        Post-Key 0x1B
        Start-Sleep -Milliseconds 300
        Post-Key 0x74
        Step "9-reloaded" 2500
    }
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
Remove-Item Env:PILOT_TEST_INPUT
Get-Content "$Profile\settings.json" -ErrorAction SilentlyContinue
$archive = Get-Content "$Profile\archive.json" -Raw -ErrorAction SilentlyContinue | ConvertFrom-Json
"archive: {0} tab(s)" -f @($archive.tabs).Count
$session = Get-Content "$Profile\session.json" -Raw -ErrorAction SilentlyContinue | ConvertFrom-Json
"session: {0} tab(s)" -f @($session.tabs).Count
Get-Content "$Out-1.log", "$Out-3.log" -ErrorAction SilentlyContinue | Select-String "settings:"
