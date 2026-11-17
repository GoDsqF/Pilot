# «Только сейчас» lives while the site is open (shell.rs expire_once_permissions): answer the
# location card with it, the page leaves for another site and comes back — the card is there again, and
# nothing was written to settings.json. Off-screen, posted input only.
# Server: WSL python3 -m http.server 8765 --bind 127.0.0.1 in scripts/tests/pages.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-once",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\once",
    [string]$Page    = "http://127.0.0.1:8765/once-test.html",
    # "Только сейчас" in the card (DIP).
    [string]$Once    = "642,109"
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
New-Item -ItemType Directory $Profile -ErrorAction SilentlyContinue | Out-Null
Use-Offscreen
$pilotArgs = @("--pilot-profile=$Profile", "--url=$Page", "--no-proxy-server")
function At([string]$xy) { $s = Get-PilotScale; $x, $y = $xy -split ','; @([int]([int]$x * $s), [int]([int]$y * $s)) }
try {
    Start-Pilot $pilotArgs $Out 5 "$Out.log"
    Step "1-ask" 0
    $x, $y = At $Once
    Post-Move $x $y; Start-Sleep -Milliseconds 200; Post-Click $x $y
    Step "2-answered" 300
    Step "3-left" 8000
    Step "4-back" 4000
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
Select-String -Path "$Out.log" -Pattern "permissions:" | ForEach-Object { $_.Line }
"settings: " + ((Get-Content "$Profile\settings.json" -Raw -ErrorAction SilentlyContinue | ConvertFrom-Json).site_permissions | ConvertTo-Json -Compress)
