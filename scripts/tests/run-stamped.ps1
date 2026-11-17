# Release pilot.exe after stamp-exe.ps1 still starts: page renders, child processes are up,
# Task Manager name is "Pilot". No input is sent (safe while the PC is in use).
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\stamped"
)
$env:PILOT_EXE = "$(Split-Path (Split-Path $PSScriptRoot))\target\bundle-release\pilot.exe"
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking

Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
try {
    Start-Pilot @("--url=$(([uri](Split-Path (Split-Path $PSScriptRoot))).AbsoluteUri)/scripts/tests/pages/osr-test.html", "--pilot-profile=$Profile") $Out 8
    $pilot = Get-PilotProcess
    $kids = Get-CimInstance Win32_Process -Filter "ParentProcessId=$($pilot.Id)" |
        ForEach-Object { [regex]::Match($_.CommandLine, "--type=\S+").Value }
    Write-Host ("children: " + (($kids | Sort-Object) -join " "))
    Write-Host ("description: " + (Get-Process -Id $pilot.Id).Description)
    Step "shot" 0
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
