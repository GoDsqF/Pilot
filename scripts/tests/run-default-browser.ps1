# Pinned tabs keep their address across a restart (engine.rs Tabs::restore), and Pilot takes a link
# the way Windows hands it to the default browser: `--single-argument <url>` at launch and from a
# second launch into the running one (engine.rs on_already_running_app_relaunch). No input at all.
# Server: WSL python3 -m http.server 8765 --bind 127.0.0.1 in scripts/tests/pages.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-default",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\default",
    [string]$Page    = "http://127.0.0.1:8765/tabs-test.html",
    [string]$File    = "$(Split-Path (Split-Path $PSScriptRoot))\scripts\tests\pages\osr-test.html"
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
$exe = if ($env:PILOT_EXE) { $env:PILOT_EXE } else { "$(Split-Path (Split-Path $PSScriptRoot))\target\bundle\pilot.exe" }
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
New-Item -ItemType Directory $Profile -ErrorAction SilentlyContinue | Out-Null
# A favorite and a pinned row that were left on another address, and a normal tab.
$tabs = @(
    @{ url = "$Page`?fav-elsewhere"; title = "elsewhere"; pin = @{ url = "$Page`?fav-home"; title = "fav home"; favorite = $true } },
    @{ url = "$Page`?pin-elsewhere"; title = "elsewhere"; pin = @{ url = "$Page`?pin-home"; title = "pin home" } },
    @{ url = "$Page`?normal"; title = "normal" }
)
[IO.File]::WriteAllText("$Profile\session.json", (@{ version = 1; tabs = $tabs; active = 2 } | ConvertTo-Json -Depth 5))

function Check([string]$name, [bool]$ok) { Write-Host ("{0}: {1}" -f $(if ($ok) { "OK" } else { "FAIL" }), $name) }
# A launch that must hand its command line to the running Pilot and exit.
function Launch-Again([string]$argument) {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $second = Start-Process -FilePath $exe -ArgumentList @("--pilot-profile=$Profile", "--single-argument", $argument) -PassThru
    $exited = $second.WaitForExit(20000)
    Write-Host ("second launch: exited={0} in {1} ms" -f $exited, $watch.ElapsedMilliseconds)
    if (-not $exited) { $second | Stop-Process -Force }
    Start-Sleep -Milliseconds 2500
}

try {
    # The address has a space and something that looks like a switch: all of it is one address.
    Start-Pilot @("--pilot-profile=$Profile", "--no-proxy-server", "--single-argument", "$Page`?at launch --pilot-unregister") $Out 8 "$Out.log"
    Step "1-launch" 0
    Launch-Again "$Page`?second"
    Step "2-second" 0
    Launch-Again $File
    Step "3-file" 0
    Launch-Again "javascript:alert(1)"
    Step "4-refused" 0
    Check "one journal: the second launch did not rotate it" (-not (Test-Path "$Profile\logs\pilot.prev.log"))
} catch { Write-Host "STOPPED: $_" }
# Session is saved on a timer while running (not at exit: tabs are closing by then).
Start-Sleep -Seconds 3
$session = Get-Content -Raw -Encoding UTF8 "$Profile\session.json" | ConvertFrom-Json
Stop-Pilot
$urls = @($session.tabs | ForEach-Object { $_.url })
$urls | ForEach-Object { Write-Host "  tab: $_" }
Check "favorite is back on its address" ($urls[0] -eq "$Page`?fav-home")
Check "pinned is back on its address" ($urls[1] -eq "$Page`?pin-home")
Check "normal tab stays where it was" ($urls -contains "$Page`?normal")
Check "address from the launch, switch-like text inside it" (@($urls | Where-Object { $_ -like "*at*launch*pilot-unregister" }).Count -eq 1)
Check "link from the second launch" ($urls -contains "$Page`?second")
Check "file from the second launch" (@($urls | Where-Object { $_ -like "file:///E:/*osr-test.html" }).Count -eq 1)
Check "script address refused" (@($urls | Where-Object { $_ -like "*alert*" }).Count -eq 0)
Check "tab count" ($urls.Count -eq 6)
Select-String -Path "$Out.log" -Pattern "launched again|PANIC" | ForEach-Object { $_.Line }
