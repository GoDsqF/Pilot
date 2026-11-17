# New-tab panel (Ctrl+T / "+ Новая вкладка"): opens in the center, suggestions, arrows, Esc.
# Input is posted to Pilot's window only (no real cursor/keyboard), so it runs while the PC is in use.
param(
    [string]$Page    = "$(([uri](Split-Path (Split-Path $PSScriptRoot))).AbsoluteUri)/scripts/tests/pages/step3-test.html",
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\launcher"
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue

# Letters and digits as posted key presses: the window's message loop turns them into text.
function Post-Text([string]$text) {
    foreach ($c in $text.ToUpper().ToCharArray()) {
        $vk = if ($c -eq '.') { 0xBE } else { [int][char]$c }
        Post-Key $vk
        Start-Sleep -Milliseconds 30
    }
}

try {
    Start-Pilot @("--url=$Page", "--pilot-profile=$Profile") $Out 6 "$Out.log"
    Step "1-start" 0
    $s = Get-PilotScale
    $px = { param($v) [int]($v * $s) }
    # One tab: the "+ Новая вкладка" row is right under it (bar 28 + tab 34 + gap).
    Post-Click (& $px 100) (& $px 83)
    Step "2-open" 400
    Post-Text "test"
    Step "3-typed" 400
    Post-Key 0x28
    Step "4-down" 300
    Post-Key 0x1B
    Step "5-closed" 400
    Post-Click (& $px 100) (& $px 83)
    Start-Sleep -Milliseconds 300
    Post-Text "example.com"
    Step "6-address" 400
    Post-Key 0x0D
    Step "7-opened" 2500
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
