# Steady page animation (pages/anim-test.html: a new full page frame every display frame), release build.
# No input is sent. Reports the cost of receiving and showing page frames and how even the frames are.
param(
    [string]$Page    = "$(([uri](Split-Path (Split-Path $PSScriptRoot))).AbsoluteUri)/scripts/tests/pages/anim-test.html",
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile",
    [string]$Frames  = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\frames.log",
    [int]$Settle     = 8,
    [int]$Seconds    = 10,
    [int]$Runs       = 3,
    [switch]$Maximize,
    [string]$Exe     = "$(Split-Path (Split-Path $PSScriptRoot))\target\bundle-release\pilot.exe"
)
$env:PILOT_EXE = $Exe
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Add-Type 'using System; using System.Runtime.InteropServices; public static class Sw { [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd); }' -ErrorAction SilentlyContinue

function Pct([double[]]$sorted, [double]$p) {
    if ($sorted.Count -eq 0) { return 0 }
    $sorted[[math]::Min($sorted.Count - 1, [int][math]::Floor($p * $sorted.Count))]
}

for ($run = 1; $run -le $Runs; $run++) {
    Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
    Remove-Item -Force $Frames -ErrorAction SilentlyContinue
    $env:PILOT_FRAME_LOG = $Frames
    Start-Pilot @("--url=$Page", "--pilot-profile=$Profile") "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\frames" $Settle
    if ($Maximize) { [Sw]::ShowWindow((Get-PilotProcess).MainWindowHandle, 3) | Out-Null; Start-Sleep -Seconds 2 }
    $kinds = @{}
    Get-CimInstance Win32_Process -Filter "Name='pilot.exe'" | ForEach-Object {
        $kind = if ($_.CommandLine -match '--type=([\w-]+)') { $Matches[1] } else { "browser" }
        $kinds[[int]$_.ProcessId] = $kind
    }
    $per0 = @{}; Get-PilotTree | ForEach-Object { $per0[$_.Id] = $_.TotalProcessorTime.TotalMilliseconds }
    $skip = (Get-Content $Frames).Count
    $t0 = [Diagnostics.Stopwatch]::StartNew()
    Start-Sleep -Seconds $Seconds
    $wall = $t0.Elapsed.TotalSeconds
    $cpu = @{}
    Get-PilotTree | ForEach-Object {
        $kind = $kinds[$_.Id]; if (-not $kind) { $kind = "other" }
        $cpu[$kind] = [double]$cpu[$kind] + ($_.TotalProcessorTime.TotalMilliseconds - [double]$per0[$_.Id])
    }
    $lines = @(Get-Content $Frames | Select-Object -Skip $skip)
    Stop-Pilot | Out-Null

    $times = New-Object System.Collections.Generic.List[double]
    $work = New-Object System.Collections.Generic.List[double]
    $present = New-Object System.Collections.Generic.List[double]
    $import = New-Object System.Collections.Generic.List[double]
    $pages = 0; $lastPage = -1; $size = ""
    foreach ($line in $lines) {
        if ($line -notmatch '^(\d+) anim=\d x=-?\d+ w=\d+ lw=\d+ work=(\d+)us page=(\d+) win=(\S+)(?: present=(\d+)us import=(\d+)us/(\d+))?') { continue }
        $times.Add([double]$Matches[1] / 1000.0); $work.Add([double]$Matches[2]); $size = $Matches[4]
        if ([int64]$Matches[3] -ne $lastPage) { $pages++; $lastPage = [int64]$Matches[3] }
        if ($Matches[5]) { $present.Add([double]$Matches[5]) }
        if ($Matches[7] -and [int]$Matches[7] -gt 0) { $import.Add([double]$Matches[6] / [int]$Matches[7]) }
    }
    $gaps = New-Object System.Collections.Generic.List[double]
    for ($i = 1; $i -lt $times.Count; $i++) { $gaps.Add($times[$i] - $times[$i - 1]) }
    $g = [double[]]($gaps | Sort-Object); $w = [double[]]($work | Sort-Object)
    $pr = [double[]]($present | Sort-Object); $im = [double[]]($import | Sort-Object)
    $median = Pct $g 0.5
    $late = @($g | Where-Object { $_ -gt 1.5 * $median }).Count
    Write-Host ("run {0}: window {1}, {2:N1} frames/s shown, {3:N1} page frames/s" -f $run, $size, ($times.Count / $wall), ($pages / $wall))
    Write-Host ("  frame gap ms: median {0:N2}  p95 {1:N2}  p99 {2:N2}  max {3:N2}  late (>1.5x median) {4} of {5}" -f $median, (Pct $g 0.95), (Pct $g 0.99), ($g | Select-Object -Last 1), $late, $g.Count)
    Write-Host ("  redraw work us: median {0:N0}  p95 {1:N0}  p99 {2:N0} | present us: median {3:N0}  p95 {4:N0} | page frame import us: median {5:N0}  p95 {6:N0}  p99 {7:N0}" -f (Pct $w 0.5), (Pct $w 0.95), (Pct $w 0.99), (Pct $pr 0.5), (Pct $pr 0.95), (Pct $im 0.5), (Pct $im 0.95), (Pct $im 0.99))
    $total = 0; $parts = @()
    foreach ($kind in ($cpu.Keys | Sort-Object)) { $total += $cpu[$kind]; $parts += ("{0} {1:N0}" -f $kind, ($cpu[$kind] / $wall)) }
    Write-Host ("  cpu ms per s: total {0:N0} | {1}" -f ($total / $wall), ($parts -join ", "))
}
