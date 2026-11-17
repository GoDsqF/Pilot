# Built-in ad blocker (shield.rs). Fresh profile: lists download (~6 MB) and the engine builds, then
# a test page on a local server (WSL: python3 -m http.server 8765 in scripts/tests/pages) tries an ad script and
# shows ad blocks. Expected title: script=blocked generic=true late=true scriptlet=true. Posted input only.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-adblock",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\adblock",
    # Not localhost: EasyList turns generic hiding off there. The name is mapped by Chromium itself.
    [string]$Page    = "http://adtest.example:8765/adblock-test.html",
    [switch]$KeepProfile,
    # The site is in the exceptions (settings.json): nothing is blocked or hidden there.
    [switch]$SiteOff
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
if (-not $KeepProfile) { Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue }
New-Item -ItemType Directory $Profile -ErrorAction SilentlyContinue | Out-Null
try {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    Start-Pilot @("--pilot-profile=$Profile", "--url=about:blank") $Out 3 "$Out.log"
    # Lists and engine: wait for engine.dat.
    while (-not (Test-Path "$Profile\Shield\resources.json") -and $sw.Elapsed.TotalSeconds -lt 120) { Start-Sleep -Milliseconds 500 }
    Start-Sleep -Seconds 3
    while (-not (Test-Path "$Profile\Shield\engine.dat") -and $sw.Elapsed.TotalSeconds -lt 120) { Start-Sleep -Milliseconds 500 }
    Write-Host ("engine ready after {0:N1} s" -f $sw.Elapsed.TotalSeconds)
    Stop-Pilot
    'adtest.example##+js(set-constant, pilotScriptlet, true)' | Set-Content -Encoding ASCII "$Profile\Shield\user.txt"
    Remove-Item "$Profile\Shield\engine.dat" -ErrorAction SilentlyContinue
    $off = if ($SiteOff) { '["adtest.example"]' } else { '[]' }
    "{ `"adblock`": true, `"adblock_off`": $off }" | Set-Content -Encoding UTF8 "$Profile\settings.json"
    # Engine rebuilt with user.txt before the page tab is created (first start builds it).
    Start-Pilot @("--pilot-profile=$Profile", "--url=about:blank") $Out 5 "$Out-1b.log"
    Stop-Pilot
    Start-Pilot @("--pilot-profile=$Profile", "--url=$Page", "--host-resolver-rules=`"MAP adtest.example 127.0.0.1`"", "--no-proxy-server") $Out 6 "$Out-2.log"
    Step "1-page" 0
    # Reload: the engine is surely loaded now (scriptlets on the first page race with startup).
    Post-Key 0x74
    Step "1b-reload" 3000
    # Shield button: left of the window buttons (3 x 40 + gap 8 + half of 50, DIP).
    Add-Type 'using System; using System.Runtime.InteropServices; public static class Client { [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; } [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r); }' -ErrorAction SilentlyContinue
    $s = Get-PilotScale
    $r = New-Object Client+RECT
    [Client]::GetClientRect((Get-PilotProcess).MainWindowHandle, [ref]$r) | Out-Null
    Post-Click ([int]($r.R - 153 * $s)) ([int](14 * $s))
    Step "2-shield" 600
    # "Block on this site" off: the page reloads unblocked (generic=false late=false), then back on.
    Post-Move ([int]($r.R - 256 * $s)) ([int](87 * $s))
    Step "2b-hover" 300
    Post-Click ([int]($r.R - 256 * $s)) ([int](87 * $s))
    Step "3-site-off" 4000
    Post-Click ([int]($r.R - 153 * $s)) ([int](14 * $s))
    Start-Sleep -Milliseconds 600
    Post-Move ([int]($r.R - 256 * $s)) ([int](87 * $s)); Start-Sleep -Milliseconds 200
    Post-Click ([int]($r.R - 256 * $s)) ([int](87 * $s))
    Step "4-site-on" 4000
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
Get-ChildItem "$Profile\Shield" | Format-Table Name, Length
Get-Content "$Profile\settings.json" -ErrorAction SilentlyContinue
Get-Content "$Out.log", "$Out-2.log" -ErrorAction SilentlyContinue | Select-String "adblock"
