# Tabs via keyboard, on a fresh throwaway profile.
param(
    [string]$Page    = "$(([uri](Split-Path (Split-Path $PSScriptRoot))).AbsoluteUri)/scripts/tests/pages/tabs-test.html",
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\m3"
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue

Start-Pilot @("--url=$Page", "--pilot-profile=$Profile") $Out
Step "1-start" 0
try {
    Press @($VK.ENTER);                    Step "2-link" 3000
    Press @($VK.CTRL, $VK.N1);             Step "3-first" 800
    Press @($VK.CTRL, $VK.ENTER);          Step "4-background" 3000
    Press @($VK.CTRL, $VK.T)
    Start-Sleep -Milliseconds 400
    Type-Text "example.org";               Step "5-typing" 300
    Press @($VK.ENTER);                    Step "6-newtab" 3000
    Press @($VK.CTRL, $VK.W);              Step "7-closed" 1000
    Press @($VK.CTRL, $VK.SHIFT, $VK.T);   Step "8-reopened" 3000
    Press @($VK.CTRL, $VK.TAB);            Step "9-next" 800
    Press @($VK.CTRL, $VK.SHIFT, $VK.TAB); Step "10-prev" 800
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
