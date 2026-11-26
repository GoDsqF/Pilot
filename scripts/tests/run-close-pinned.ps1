# Closing the active pinned / favorite tab must leave the window empty (no neighbour opens);
# closing an active normal tab opens the next one. Session: favorite F, pinned P, normal A, B.
# Off-screen. -Mode: shot (just look), pinned-menu, pinned-middle, favorite-middle, normal-cross.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-close-pinned",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\close-pinned",
    [string]$Mode = "shot", [int]$Active = 1,
    # DIP points: the row/tile to act on, the menu item offset from it.
    [int]$X = 100, [int]$Y = 100, [int]$ItemDy = 0
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Use-Offscreen
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
New-Item -ItemType Directory $Profile, (Split-Path $Out) -ErrorAction SilentlyContinue | Out-Null
# Server: WSL python3 -m http.server 8765 --bind 127.0.0.1 in scripts/tests/pages (data: URLs aren't restored).
function Page([string]$name) { "http://127.0.0.1:8765/close-test.html?$name" }
$f = Page "Fav"; $p = Page "Pinned"; $a = Page "NormalA"; $b = Page "NormalB"
$session = @{
    version = 1; active = $Active
    tabs = @(
        @{ url = $f; title = "Fav"; pin = @{ url = $f; title = "Fav"; favorite = $true } },
        @{ url = $p; title = "Pinned"; pin = @{ url = $p; title = "Pinned" } },
        @{ url = $a; title = "NormalA" },
        @{ url = $b; title = "NormalB" }
    )
}
[IO.File]::WriteAllText("$Profile\session.json", ($session | ConvertTo-Json -Depth 5))   # no BOM
try {
    Start-Pilot @("--pilot-profile=$Profile", "--no-proxy-server") $Out 7 "$Out.log"
    $s = Get-PilotScale
    function Px([int]$v) { [int]($v * $s) }
    Step "1-before" 500
    switch ($Mode) {
        "pinned-menu" {
            Post-RightClick (Px $X) (Px $Y); Step "2-menu" 700
            if ($ItemDy -ne 0) { Post-Move (Px ($X + 30)) (Px ($Y + $ItemDy)); Start-Sleep -Milliseconds 200; Post-Click (Px ($X + 30)) (Px ($Y + $ItemDy)) }
        }
        { $_ -like "*-middle" } {
            $l = [IntPtr](((Px $Y) -shl 16) -bor ((Px $X) -band 0xFFFF)); $h = (Get-PilotProcess).MainWindowHandle
            Post-Move (Px $X) (Px $Y); Start-Sleep -Milliseconds 200
            [W]::PostMessage($h, 0x0207, [IntPtr]0x10, $l) | Out-Null; [W]::PostMessage($h, 0x0208, [IntPtr]::Zero, $l) | Out-Null
        }
        "normal-cross" { Post-Move (Px $X) (Px $Y); Start-Sleep -Milliseconds 300; Post-Click (Px $X) (Px $Y) }
    }
    if ($Mode -ne "shot") { Step "3-after" 2000 }
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
Remove-Item Env:PILOT_TEST_INPUT, Env:PILOT_TEST_OFFSCREEN -ErrorAction SilentlyContinue
Get-Content -Encoding UTF8 "$Out.log" -ErrorAction SilentlyContinue | Select-String "tab \d+: clos|PANIC"
