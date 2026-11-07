# CPU cost of sidebar animations across ALL Pilot processes (UI, renderer, GPU), release build.
# Ctrl+S (page relayout every frame) vs hover reveal (page only moves). Use a static heavy page
# (scripts/heavy-test.html): live sites animate on their own and drown the numbers.
param(
    [string]$Page    = "file:///E:/Projects/browser/scripts/heavy-test.html",
    [string]$Profile = "E:\Projects\browser\target\test-profile",
    [string]$Frames  = "E:\Projects\browser\scripts\frames.log",
    [int]$Count      = 10,
    [string]$Exe     = "E:\Projects\browser\target\bundle-release\pilot.exe",
    [switch]$Osr
)
$env:PILOT_EXE = $Exe
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
$saved = New-Object W+POINT
[W]::GetCursorPos([ref]$saved) | Out-Null

function Total-Ms { Get-PilotCpuMs }
function Measure-Phase([scriptblock]$body) {
    $cpu0 = Total-Ms; $t0 = [Diagnostics.Stopwatch]::StartNew()
    & $body
    @{ Wall = $t0.Elapsed.TotalMilliseconds; Cpu = (Total-Ms) - $cpu0 }
}

# Animated frames grouped into runs (gap > 60 ms = new run): frames, relayouts (width changes), UI work.
function Read-Runs {
    $runs = @(); $run = $null; $last = 0
    foreach ($line in Get-Content $Frames) {
        # lw = width Chromium lays the page out at; it changes only on a real relayout.
        if ($line -notmatch '^(\d+) anim=1 x=-?\d+ w=\d+ lw=(\d+) work=(\d+)us') { continue }
        $t = [int64]$Matches[1]; $w = [int]$Matches[2]; $work = [int]$Matches[3]
        if (-not $run -or ($t - $last) -gt 60000) {
            $run = [pscustomobject]@{ Frames = 0; Relayouts = 0; Work = 0; Width = $w }; $runs += $run
        }
        $run.Frames++; $run.Work += $work
        if ($w -ne $run.Width) { $run.Relayouts++; $run.Width = $w }
        $last = $t
    }
    $runs
}

$wait = 450
& {
    Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
    Remove-Item -Force $Frames -ErrorAction SilentlyContinue
    $env:PILOT_FRAME_LOG = $Frames
    $mode = @(); if ($Osr) { $mode = @("--pilot-osr") }
    Start-Pilot ($mode + @("--url=$Page", "--pilot-profile=$Profile")) "E:\Projects\browser\scripts\cost" 12
    try {
        Move-Cursor 700 400
        $idle1 = Measure-Phase { Start-Sleep -Milliseconds 3000 }
        $ctrl = Measure-Phase {
            for ($i = 0; $i -lt $Count; $i++) { Press @($VK.CTRL, 0x53); Start-Sleep -Milliseconds $wait }
        }
        Press @($VK.CTRL, 0x53); Start-Sleep -Milliseconds 800   # collapse for hover
        $hover = Measure-Phase {
            for ($i = 0; $i -lt $Count / 2; $i++) {
                Move-Cursor 2 400;   Start-Sleep -Milliseconds $wait
                Move-Cursor 700 400; Start-Sleep -Milliseconds ($wait + 300)
            }
        }
        $idle2 = Measure-Phase { Start-Sleep -Milliseconds 3000 }
    } catch { Write-Host "STOPPED: $_" }
    Stop-Pilot

    $base = [math]::Min($idle1.Cpu / $idle1.Wall, $idle2.Cpu / $idle2.Wall)
    $runs = @(Read-Runs)
    $toggles = $runs | Select-Object -First $Count
    $peeks = $runs | Select-Object -Skip ($Count + 1)
    Write-Host ("  idle cpu: {0:N0} / {1:N0} ms per s (before / after)" -f ($idle1.Cpu / $idle1.Wall * 1000), ($idle2.Cpu / $idle2.Wall * 1000))
    foreach ($p in @(@("ctrl+s", $ctrl, $toggles), @("hover", $hover, $peeks))) {
        $name, $m, $rs = $p
        $n = [math]::Max(@($rs).Count, 1)
        $extra = $m.Cpu - $base * $m.Wall
        $frameSum = ($rs | Measure-Object Frames -Sum).Sum; $relayouts = ($rs | Measure-Object Relayouts -Sum).Sum
        $work = ($rs | Measure-Object Work -Sum).Sum
        Write-Host ("  {0,-7} animations {1,2}  cpu above idle {2,5:N0} ms = {3,5:N1} ms each | frames {4,4:N1}, relayouts {5,4:N1}, UI work {6,4:N2} ms/frame" -f `
            $name, @($rs).Count, $extra, ($extra / $n), ($frameSum / $n), ($relayouts / $n), ($work / [math]::Max($frameSum, 1) / 1000))
    }
}
[W]::SetCursorPos($saved.X, $saved.Y) | Out-Null
