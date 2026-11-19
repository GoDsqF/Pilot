# Incognito (engine.rs enter_private / leave_private, private_context): a normal page stores a cookie
# and localStorage; "Открыть ссылку в инкогнито" opens the same site in a private tab — it must see
# nothing; leave by the badge, enter again — empty again; normal storage untouched; no private
# address in history.json / session.json. Page titles show what the storage had. 4-left.png: the normal
# tab keeps its icon after incognito (the page has one).
# Server: WSL python3 -m http.server 8765 --bind 127.0.0.1 in scripts/tests/pages. Off-screen.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-private",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\private",
    # Page point on the link, the menu item under it (offset), the badge — DIP.
    [int]$LinkX = 700, [int]$LinkY = 150, [int]$ItemDy = 0, [int]$BadgeX = 150
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Use-Offscreen
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
New-Item -ItemType Directory $Profile, (Split-Path $Out) -ErrorAction SilentlyContinue | Out-Null
$page = "http://127.0.0.1:8765/private-test.html"
try {
    Start-Pilot @("--pilot-profile=$Profile", "--url=$page`?set=normal", "--no-proxy-server") $Out 7 "$Out.log"
    $s = Get-PilotScale
    $h = (Get-PilotProcess).MainWindowHandle
    function Px([int]$v) { [int]($v * $s) }
    function RightClick([int]$x, [int]$y) {
        $l = [IntPtr](((Px $y) -shl 16) -bor ((Px $x) -band 0xFFFF))
        [W]::PostMessage($h, 0x0200, [IntPtr]::Zero, $l) | Out-Null; Start-Sleep -Milliseconds 150
        [W]::PostMessage($h, 0x0204, [IntPtr]2, $l) | Out-Null
        [W]::PostMessage($h, 0x0205, [IntPtr]::Zero, $l) | Out-Null
    }
    function At([int]$x, [int]$y) { Post-Move (Px $x) (Px $y); Start-Sleep -Milliseconds 200; Post-Click (Px $x) (Px $y) }
    Post-Key 0x74; Step "1-normal-reloaded" 2000              # F5: "cookie normal · ls normal"
    RightClick $LinkX $LinkY; Step "2-menu" 700
    if ($ItemDy -eq 0) { throw "no -ItemDy: see 2-menu.png" }
    At ($LinkX + 40) ($LinkY + $ItemDy); Step "3-private" 2500   # must be "cookie none · ls none"
    At $BadgeX 14; Step "4-left" 1500                          # badge: back to normal
    RightClick $LinkX $LinkY; Start-Sleep -Milliseconds 700
    At ($LinkX + 40) ($LinkY + $ItemDy); Step "5-private-again" 2500   # wiped: "none · none" again
    At $BadgeX 14; Start-Sleep -Milliseconds 1000
    Post-Key 0x74; Step "6-normal-after" 2000                  # still "normal · normal"
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
Remove-Item Env:PILOT_TEST_INPUT, Env:PILOT_TEST_OFFSCREEN -ErrorAction SilentlyContinue
Get-Content -Encoding UTF8 "$Out.log" -ErrorAction SilentlyContinue | Select-String "private|PANIC"
foreach ($f in "history.json", "session.json") {
    $text = Get-Content -Raw -Encoding UTF8 "$Profile\$f" -ErrorAction SilentlyContinue
    "{0}: {1}" -f $f, $(if ($text -match "\?private") { "LEAK: private address saved" } else { "no private address" })
}
