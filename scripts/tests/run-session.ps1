# Pinned tabs + session restore: two launches on one throwaway profile.
param(
    [string]$Page    = "file:///E:/Projects/browser/scripts/tests/pages/tabs-test.html",
    [string]$Profile = "E:\Projects\browser\target\test-profile",
    [string]$Out     = "E:\Projects\browser\target\test-out\m4a"
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue

Write-Host "--- run 1: open, pin, unload pinned"
Start-Pilot @("--url=$Page", "--pilot-profile=$Profile") $Out
try {
    Press @($VK.ENTER);           Step "1-link" 3000
    Press @($VK.CTRL, $VK.D);     Step "2-pinned" 800
    Press @($VK.CTRL, $VK.W);     Step "3-unloaded" 1500
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
Write-Host "--- session.json"
Get-Content -Encoding UTF8 "$Profile\session.json"

Write-Host "--- run 2: restore"
Start-Pilot @("--pilot-profile=$Profile") $Out
try {
    Step "4-restored" 0
    Press @($VK.CTRL, $VK.N1);    Step "5-woken" 3000
    Press @($VK.CTRL, $VK.D);     Step "6-unpinned" 800
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
Write-Host "--- session.json"
Get-Content -Encoding UTF8 "$Profile\session.json"
