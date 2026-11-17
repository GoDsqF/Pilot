# Built-in ad blocker on a real site (normal network settings): blocked count in the top bar.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-adblock",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\adblock-site",
    [string]$Url     = "https://lenta.ru/",
    [int]$Wait       = 25
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
try {
    Start-Pilot @("--pilot-profile=$Profile", "--url=$Url") $Out $Wait "$Out.log"
    Step "1-site" 0
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
Get-Content "$Out.log" | Select-String "adblock"
