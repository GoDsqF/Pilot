# Built-in ad blocker on a real site (normal network settings): blocked count in the top bar.
param(
    [string]$Profile = "E:\Projects\browser\target\test-profile-adblock",
    [string]$Out     = "E:\Projects\browser\scripts\adblock-site",
    [string]$Url     = "https://lenta.ru/"
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
try {
    Start-Pilot @("--pilot-profile=$Profile", "--url=$Url") $Out 25 "$Out.log"
    Step "1-site" 0
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
Get-Content "$Out.log" | Select-String "adblock"
