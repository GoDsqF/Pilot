# Fresh profile: lists, uBlock Origin scriptlets (hidden page) and both engines. Prints the log.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-adblock",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\adblock-lists"
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
try {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    Start-Pilot @("--pilot-profile=$Profile", "--url=about:blank") $Out 3 "$Out.log"
    while (-not ((Test-Path "$Profile\Shield\resources.json") -and (Select-String -Quiet "engine built" "$Out.log")) -and $sw.Elapsed.TotalSeconds -lt 120) { Start-Sleep -Milliseconds 500 }
    Start-Sleep -Seconds 3
    Write-Host ("ready after {0:N1} s" -f $sw.Elapsed.TotalSeconds)
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
Get-ChildItem "$Profile\Shield" | Format-Table Name, Length
Get-Content "$Out.log" | Select-String "adblock"
