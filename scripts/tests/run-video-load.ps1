# Page frames under GPU load, like video while a game is running. Pilot runs off screen with a page
# that changes every display frame; gpu_load (crates/pilot/examples/gpu_load.rs) keeps the GPU busy.
# Runs: no load, then load. Before the fix (blocking wait for each frame copy) load cut ~119 to ~17 frames/s.
# Build the load tool first: scripts\cargo.cmd build --release -p pilot --example gpu_load
param(
    [string]$Page    = "$(([uri](Split-Path (Split-Path $PSScriptRoot))).AbsoluteUri)/scripts/tests/pages/anim-test.html",
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile",
    [string]$Frames  = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\video-load.log",
    [string]$Exe     = "$(Split-Path (Split-Path $PSScriptRoot))\target\bundle-release\pilot.exe",
    [string]$Load    = "$(Split-Path (Split-Path $PSScriptRoot))\target\release\examples\gpu_load.exe",
    # GPU time of one load submission, ms (a game frame).
    [double]$Ms      = 12,
    [int]$Settle     = 8,
    [int]$Seconds    = 10,
    [string[]]$Modes = @("idle", "load")
)
$env:PILOT_EXE = $Exe
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
if (-not (Test-Path $Load)) { throw "load tool not found: $Load" }

function Pct([double[]]$sorted, [double]$p) {
    if ($sorted.Count -eq 0) { return 0 }
    $sorted[[math]::Min($sorted.Count - 1, [int][math]::Floor($p * $sorted.Count))]
}

Use-Offscreen
foreach ($mode in $Modes) {
    Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
    Remove-Item -Force $Frames -ErrorAction SilentlyContinue
    $env:PILOT_FRAME_LOG = $Frames
    $loader = $null
    if ($mode -ne "idle") {
        $loader = Start-Process -FilePath $Load -ArgumentList @("--seconds", "$($Settle + $Seconds + 20)", "--ms", "$Ms") -PassThru -WindowStyle Hidden `
            -RedirectStandardOutput "$Frames.load.txt"
        Start-Sleep -Seconds 3
    }
    try {
        Start-Pilot @("--url=$Page", "--pilot-profile=$Profile") "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\video-load" $Settle
        $skip = (Get-Content $Frames).Count
        $t0 = [Diagnostics.Stopwatch]::StartNew()
        Start-Sleep -Seconds $Seconds
        $wall = $t0.Elapsed.TotalSeconds
        $lines = @(Get-Content $Frames | Select-Object -Skip $skip)
    } finally {
        Stop-Pilot | Out-Null
        if ($loader -and -not $loader.HasExited) { Stop-Process -Id $loader.Id -Force -ErrorAction SilentlyContinue }
    }

    $pageTimes = New-Object System.Collections.Generic.List[double]
    $present = New-Object System.Collections.Generic.List[double]
    $import = New-Object System.Collections.Generic.List[double]
    $shown = 0; $lastPage = -1
    foreach ($line in $lines) {
        if ($line -notmatch '^(\d+) anim=\d x=-?\d+ w=\d+ lw=\d+ work=(\d+)us page=(\d+) win=(\S+)(?: present=(\d+)us import=(\d+)us/(\d+))?') { continue }
        $shown++
        if ([int64]$Matches[3] -ne $lastPage) { $pageTimes.Add([double]$Matches[1] / 1000.0); $lastPage = [int64]$Matches[3] }
        if ($Matches[5]) { $present.Add([double]$Matches[5]) }
        if ($Matches[7] -and [int]$Matches[7] -gt 0) { $import.Add([double]$Matches[6] / [int]$Matches[7]) }
    }
    $gaps = New-Object System.Collections.Generic.List[double]
    for ($i = 1; $i -lt $pageTimes.Count; $i++) { $gaps.Add($pageTimes[$i] - $pageTimes[$i - 1]) }
    $g = [double[]]($gaps | Sort-Object); $pr = [double[]]($present | Sort-Object); $im = [double[]]($import | Sort-Object)
    $loadLine = if ($loader) { (Get-Content "$Frames.load.txt" -ErrorAction SilentlyContinue | Select-String '^load:' | Select-Object -Last 1) } else { "" }
    Write-Host ("{0}: {1:N1} page frames/s, {2:N1} redraws/s {3}" -f $mode, ($pageTimes.Count / $wall), ($shown / $wall), $loadLine)
    Write-Host ("  page frame gap ms: median {0:N1}  p95 {1:N1}  p99 {2:N1}  max {3:N1}" -f (Pct $g 0.5), (Pct $g 0.95), (Pct $g 0.99), ($g | Select-Object -Last 1))
    Write-Host ("  present us: median {0:N0}  p95 {1:N0} | import us: median {2:N0}  p95 {3:N0}  p99 {4:N0}" -f (Pct $pr 0.5), (Pct $pr 0.95), (Pct $im 0.5), (Pct $im 0.95), (Pct $im 0.99))
}
