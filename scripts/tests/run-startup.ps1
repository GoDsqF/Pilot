# Startup: from the process start to the first drawn window frame and to the first page frame on
# screen, release build, a local page (no network), a profile that already exists (the usual case).
# Then the cost of sitting idle: processes, memory, CPU. Hands-off, off screen. No input is sent.
param(
    [string]$Page    = "$(([uri](Split-Path (Split-Path $PSScriptRoot))).AbsoluteUri)/scripts/tests/pages/heavy-test.html",
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-startup",
    [string]$Frames  = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\startup-frames.log",
    [int]$Runs       = 7,
    [int]$Idle       = 0,
    [string]$Exe     = "$(Split-Path (Split-Path $PSScriptRoot))\target\bundle-release\pilot.exe",
    [string]$Settings = '{ "adblock": true }'
)
$env:PILOT_EXE = $Exe
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
$ErrorActionPreference = "Stop"

function Median([double[]]$values) { $s = $values | Sort-Object; $s[[int][math]::Floor(($s.Count - 1) / 2)] }

Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Profile | Out-Null
$Settings | Set-Content -Encoding UTF8 "$Profile\settings.json"
$env:PILOT_FRAME_LOG = $Frames
Use-Offscreen
$toWindow = @(); $toPage = @(); $cpuStart = @()
try {
    # Run 0 creates the profile and fetches the blocker's lists: not measured.
    for ($run = 0; $run -le $Runs; $run++) {
        '{ "version": 1, "tabs": [] }' | Set-Content -Encoding UTF8 "$Profile\session.json"
        Remove-Item -Force $Frames -ErrorAction SilentlyContinue
        Start-Pilot @("--pilot-profile=$Profile", "--url=$Page") "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\startup" $(if ($run) { 4 } else { 25 })
        $p = Get-PilotProcess
        $start = [int64](($p.StartTime.ToUniversalTime() - [datetime]'1970-01-01').TotalMilliseconds * 1000)
        $spent = Get-PilotCpuMs
        $first = 0; $shown = 0
        foreach ($line in Get-Content $Frames) {
            if ($line -notmatch '^(\d+) anim=') { continue }
            $t = ([int64]$Matches[1] - $start) / 1000.0
            if (-not $first) { $first = $t }
            if ($line -match ' page=([1-9]\d*) ') { $shown = $t; break }
        }
        if ($run) {
            $toWindow += $first; $toPage += $shown; $cpuStart += $spent
            Write-Host ("run {0}: window {1,5:N0} ms, page {2,5:N0} ms, cpu in the first 4 s {3,5:N0} ms" -f $run, $first, $shown, $spent)
        }
        if ($run -eq $Runs -and $Idle) {
            Start-Sleep -Seconds 6
            $kinds = @{}
            Get-CimInstance Win32_Process -Filter "Name='pilot.exe'" | ForEach-Object {
                $kind = if ($_.CommandLine -match '--type=([\w-]+)') { $Matches[1] } else { "browser (UI)" }
                if ($_.CommandLine -match '--utility-sub-type=([\w.]+)') { $kind += " " + $Matches[1] }
                $kinds[[int]$_.ProcessId] = $kind
            }
            $per0 = @{}; Get-PilotTree | ForEach-Object { $per0[$_.Id] = $_.TotalProcessorTime.TotalMilliseconds }
            $cpu0 = Get-PilotCpuMs
            Start-Sleep -Seconds $Idle
            $spentIdle = (Get-PilotCpuMs) - $cpu0
            $total = 0
            Get-PilotTree | ForEach-Object {
                $total += $_.PrivateMemorySize64
                Write-Host ("  cpu {0,6:N0} ms  private {1,5} MB  {2}" -f ($_.TotalProcessorTime.TotalMilliseconds - $per0[$_.Id]), [int]($_.PrivateMemorySize64 / 1MB), $kinds[$_.Id])
            }
            Write-Host ("idle {0} s: cpu {1:N0} ms ({2:N2}% of one core), {3} processes, private memory {4:N0} MB" -f $Idle, $spentIdle, ($spentIdle / ($Idle * 10)), @(Get-PilotTree).Count, ($total / 1MB))
        }
        Stop-Pilot
    }
} finally {
    Stop-Pilot
    Remove-Item Env:PILOT_TEST_OFFSCREEN, Env:PILOT_TEST_INPUT, Env:PILOT_FRAME_LOG -ErrorAction SilentlyContinue
}
Write-Host ("median of {0}: window {1:N0} ms (min {2:N0}, max {3:N0}), page {4:N0} ms (min {5:N0}, max {6:N0}), cpu in 4 s {7:N0} ms" -f $Runs,
    (Median $toWindow), ($toWindow | Measure-Object -Minimum).Minimum, ($toWindow | Measure-Object -Maximum).Maximum,
    (Median $toPage), ($toPage | Measure-Object -Minimum).Minimum, ($toPage | Measure-Object -Maximum).Maximum, (Median $cpuStart))
