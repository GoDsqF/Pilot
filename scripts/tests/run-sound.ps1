# Speaker mark on the tab that plays sound (video.rs Hearing, ui.rs paint_speaker): a player on the
# page, a player that is not on the page (new Audio(), like music sites), and a muted one — no mark.
# Posted input only (hands-off); a very quiet tone plays for a few seconds.
# Server: WSL python3 -m http.server 8765 --bind 127.0.0.1 in scripts/tests/pages.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-sound",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\sound",
    [string]$Page    = "http://127.0.0.1:8765/sound-test.html"
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
New-Item -ItemType Directory $Profile -ErrorAction SilentlyContinue | Out-Null
$tabs = @(
    @{ url = "$Page`?detached"; title = "detached"; pin = @{ url = "$Page`?detached"; title = "detached"; favorite = $true } },
    @{ url = "about:blank"; title = "pinned"; pin = @{ url = "about:blank"; title = "pinned" } },
    @{ url = "$Page"; title = "attached" },
    @{ url = "$Page`?muted"; title = "muted" }
)
[IO.File]::WriteAllText("$Profile\session.json", (@{ version = 1; tabs = $tabs; active = 2 } | ConvertTo-Json -Depth 5))
Use-Offscreen
try {
    Start-Pilot @("--pilot-profile=$Profile", "--no-proxy-server") $Out 8 "$Out.log"
    $s = Get-PilotScale
    function At([int]$x, [int]$y) { Post-Move ([int]($x * $s)) ([int]($y * $s)); Start-Sleep -Milliseconds 200; Post-Click ([int]($x * $s)) ([int]($y * $s)) }
    At 700 400;  Step "1-attached-plays" 2000
    At 100 223;  Start-Sleep -Seconds 3      # row "muted": wake it
    At 700 400;  Step "2-muted-plays" 2000
    At 138 52;   Start-Sleep -Seconds 3      # favorite tile "detached"
    At 700 400;  Step "3-detached-plays" 2500
    At 700 400;  Step "4-detached-paused" 2000
    At 100 187;  Start-Sleep -Seconds 1      # back to "attached"
    At 700 400;  Step "5-all-quiet" 2000
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
Select-String -Path "$Out.log" -Pattern "sound|PANIC|video probe" | ForEach-Object { $_.Line }
