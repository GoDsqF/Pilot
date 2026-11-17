# Idle cost: CPU of all Pilot processes and UI frame count while nobody touches it. No input sent.
param(
    [string]$Page    = "https://en.wikipedia.org/wiki/Web_browser",
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile",
    [string]$Frames  = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\frames.log",
    [int]$Settle     = 8,
    [int]$Seconds    = 5
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
Remove-Item -Force $Frames -ErrorAction SilentlyContinue
$env:PILOT_FRAME_LOG = $Frames
function Total-Ms { Get-PilotCpuMs }

Start-Pilot @("--url=$Page", "--pilot-profile=$Profile") "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\idle" $Settle
$frames0 = (Get-Content $Frames).Count
$per0 = @{}; Get-PilotTree | ForEach-Object { $per0[$_.Id] = $_.TotalProcessorTime.TotalMilliseconds }
$cpu0 = Total-Ms
Start-Sleep -Seconds $Seconds
$cpu = (Total-Ms) - $cpu0
$frames = (Get-Content $Frames).Count - $frames0
$kinds = @{}
Get-CimInstance Win32_Process -Filter "Name='pilot.exe'" | ForEach-Object {
    $kind = if ($_.CommandLine -match '--type=([\w-]+)') { $Matches[1] } else { "browser (UI)" }
    if ($_.CommandLine -match '--utility-sub-type=([\w.]+)') { $kind += " " + $Matches[1] }
    $kinds[[int]$_.ProcessId] = $kind
}
Get-PilotTree | ForEach-Object {
    $d = $_.TotalProcessorTime.TotalMilliseconds - $per0[$_.Id]
    Write-Host ("  cpu {0,6:N0} ms  ws {1,5} MB  {2}" -f $d, [int]($_.WorkingSet64/1MB), $kinds[$_.Id])
}
Write-Host ("idle {0}s: cpu {1:N0} ms ({2:N1}% of one core), UI frames {3}" -f $Seconds, $cpu, ($cpu / ($Seconds * 10)), $frames)
Stop-Pilot
