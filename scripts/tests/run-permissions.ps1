# Site permissions (permissions.rs, ui.rs ask_card): the test page asks for location, then the
# microphone. Allow the first, deny the second; after a reload both are answered without a card.
# Server: WSL python3 -m http.server 8765 --bind 127.0.0.1 in scripts/tests/pages. Posted input only.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-permissions",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\permissions",
    [string]$Page    = "http://127.0.0.1:8765/permissions-test.html",
    # Card buttons (DIP, from the window's left edge / top): any answers for location and microphone
    # ("Только сейчас" 642,109 / "Разрешить всегда" 763,109 / "Запретить" 545,109).
    [string]$Allow   = "",
    [string]$Deny    = "",
    # "Разрешено" of the microphone row in the settings (after scrolling), e.g. "586,576".
    [string]$MicAllow = ""
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
New-Item -ItemType Directory $Profile -ErrorAction SilentlyContinue | Out-Null
$env:PILOT_TEST_INPUT = "1"
$pilotArgs = @("--pilot-profile=$Profile", "--url=$Page", "--no-proxy-server")
function At([string]$xy) { $s = Get-PilotScale; $x, $y = $xy -split ','; @([int]([int]$x * $s), [int]([int]$y * $s)) }
try {
    Start-Pilot $pilotArgs $Out 6 "$Out-1.log"
    Step "1-ask-location" 0
    if ($Allow) {
        $x, $y = At $Allow
        Post-Move $x $y; Start-Sleep -Milliseconds 200; Post-Click $x $y
        Step "2-ask-mic" 1500
        $x, $y = At $Deny
        Post-Move $x $y; Start-Sleep -Milliseconds 200; Post-Click $x $y
        Step "3-answered" 1500
        Post-Key 0x74
        Step "4-reloaded" 6000
        # Settings: gear, scroll to "Разрешения сайтов".
        Add-Type 'using System; using System.Runtime.InteropServices; public static class Client { [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; } [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r); [StructLayout(LayoutKind.Sequential)] public struct PT { public int X, Y; } [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref PT p); }' -ErrorAction SilentlyContinue
        $s = Get-PilotScale
        $h = (Get-PilotProcess).MainWindowHandle
        $r = New-Object Client+RECT
        [Client]::GetClientRect($h, [ref]$r) | Out-Null
        $gx = [int]((260 - 10 - 17) * $s); $gy = [int]($r.B - 27 * $s)
        Post-Move $gx $gy; Start-Sleep -Milliseconds 200; Post-Click $gx $gy
        Start-Sleep -Milliseconds 600
        $pt = New-Object Client+PT; $pt.X = [int]($r.R / 2); $pt.Y = [int]($r.B / 2)
        [Client]::ClientToScreen($h, [ref]$pt) | Out-Null
        Post-Move ([int]($r.R / 2)) ([int]($r.B / 2))
        for ($i = 0; $i -lt 6; $i++) {
            [W]::PostMessage($h, 0x020A, [IntPtr](-120 -shl 16), [IntPtr](($pt.Y -shl 16) -bor ($pt.X -band 0xFFFF))) | Out-Null
            Start-Sleep -Milliseconds 50
        }
        Step "5-settings" 600
        if ($MicAllow) {
            $x, $y = At $MicAllow
            Post-Move $x $y; Start-Sleep -Milliseconds 200; Post-Click $x $y
            Step "6-mic-allowed" 500
            Post-Key 0x1B
            Start-Sleep -Milliseconds 300
            Post-Key 0x74
            Step "7-reloaded" 4000
        }
    }
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
Remove-Item Env:PILOT_TEST_INPUT
(Get-Content "$Profile\settings.json" -Raw -ErrorAction SilentlyContinue | ConvertFrom-Json).site_permissions | ConvertTo-Json -Compress
