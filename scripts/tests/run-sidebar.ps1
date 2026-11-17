# Sidebar collapse (Ctrl+S), peek (Ctrl+L), persistence. Fresh throwaway profile.
param(
    [string]$Page    = "https://example.com/",
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\m4s"
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue

Start-Pilot @("--url=$Page", "--pilot-profile=$Profile") $Out
try {
    Step "1-start" 0
    Press @($VK.CTRL, 0x53)
    Save-Window "2-mid-a"; Save-Window "2-mid-b"
    Step "3-collapsed" 600
    Press @($VK.CTRL, 0x4C);  Step "4-peek" 600
    Press @(0x1B);            Step "5-hidden-again" 600
    Press @($VK.CTRL, 0x53);  Step "6-expanded" 600
    Press @($VK.CTRL, 0x53);  Step "7-collapsed-again" 600
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot

Start-Pilot @("--pilot-profile=$Profile") $Out
Step "8-restored-collapsed" 0
Stop-Pilot
