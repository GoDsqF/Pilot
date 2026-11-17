# Runs a browserbench.org benchmark hands-off and prints the score. No input is sent: the page is
# driven over the DevTools port of the instance this script starts (test profile, closed afterwards).
#   -Bench speedometer | jetstream | motionmark | micro (pages\dom-micro.html: single engine operations, ms)
#       -Runs N (a fresh browser each run)
#   -Exe: any Chromium-based exe that takes --remote-debugging-port, e.g. CEF's own cefclient.exe
#         (same engine without Pilot) as the reference.
#   -Maximize: maximized window (MotionMark picks its stage by the page size: compare at equal sizes).
#   -Details <file>: Speedometer only, per-suite times (ms, mean of iterations; sync = script, async = layout and paint) as JSON.
#   -Extra: more command-line switches, to compare variants. -ExtraFile: the same, one per line.
# Close other heavy programs first: the score follows whatever else loads the processor.
param(
    [ValidateSet("speedometer", "jetstream", "motionmark", "micro")][string]$Bench = "speedometer",
    [string]$Exe     = "$(Split-Path (Split-Path $PSScriptRoot))\target\bundle-release\pilot.exe",
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile",
    [string[]]$Extra = @(),
    [string]$ExtraFile = "",
    [int]$Runs       = 1,
    [switch]$Maximize,
    [string]$Details = "",
    [int]$Port       = 9333,
    [int]$Settle     = 12,
    [int]$Timeout    = 1500
)
$ErrorActionPreference = "Stop"
Add-Type 'using System; using System.Runtime.InteropServices; public static class Sw { [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd); }'
$benches = @{
    speedometer = @{
        url  = "https://browserbench.org/Speedometer3.1/?startAutomatically=true"
        done = "(() => { const n = document.getElementById('result-number'); const ok = location.hash === '#summary' && n && n.textContent.trim(); return ok ? n.textContent.trim() + ' ' + (document.getElementById('confidence-number') || {textContent: ''}).textContent.trim() : ''; })()"
    }
    jetstream = @{
        url  = "https://browserbench.org/JetStream/"
        # The page has no autostart parameter: start once it is ready, then wait for the summary.
        done = "(() => { if (!globalThis.pilotStarted) { if (globalThis.JetStream && JetStream.isReady !== false && document.querySelector('#status a, #status button')) { globalThis.pilotStarted = 1; JetStream.start(); } return ''; } const s = document.querySelector('#result-summary .score'); return s && s.textContent.trim() ? s.textContent.trim() : ''; })()"
    }
    motionmark = @{
        url  = "https://browserbench.org/MotionMark1.3.1/"
        done = "(() => { if (!globalThis.pilotStarted) { if (globalThis.benchmarkController && document.querySelector('#intro button:not([disabled])')) { globalThis.pilotStarted = 1; benchmarkController.startBenchmark(); } return ''; } const s = document.querySelector('#results .score'); const shown = document.querySelector('#results.selected'); return shown && s && s.textContent.trim() ? s.textContent.trim() + ' ' + (document.querySelector('#results .confidence') || {textContent: ''}).textContent.trim() : ''; })()"
    }
}
$benches.micro = @{
    url  = "file:///" + ("$PSScriptRoot\pages\dom-micro.html" -replace "\\", "/")
    done = "globalThis.microResult || ''"
}
$test = $benches[$Bench]
if ($ExtraFile) { $Extra += @(Get-Content $ExtraFile | Where-Object { $_ }) }

$script:id = 0
function Cdp($ws, [string]$method, $params) {
    $script:id++
    $text = @{ id = $script:id; method = $method; params = $params } | ConvertTo-Json -Depth 6 -Compress
    $bytes = [Text.Encoding]::UTF8.GetBytes($text)
    $ws.SendAsync([ArraySegment[byte]]::new($bytes), "Text", $true, [Threading.CancellationToken]::None).Wait()
    $buffer = New-Object byte[] 65536
    while ($true) {
        $stream = New-Object IO.MemoryStream
        do {
            $got = $ws.ReceiveAsync([ArraySegment[byte]]::new($buffer), [Threading.CancellationToken]::None).Result
            $stream.Write($buffer, 0, $got.Count)
        } until ($got.EndOfMessage)
        $reply = [Text.Encoding]::UTF8.GetString($stream.ToArray()) | ConvertFrom-Json
        if ($reply.id -eq $script:id) { return $reply }
    }
}

$scores = @()
for ($run = 1; $run -le $Runs; $run++) {
    Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
    $arguments = @("--url=about:blank", "--pilot-profile=$Profile", "--user-data-dir=$Profile", "--remote-debugging-port=$Port") + $Extra
    $p = Start-Process -FilePath $Exe -ArgumentList $arguments -PassThru
    try {
        Start-Sleep -Seconds $Settle
        if ($Maximize) { $p.Refresh(); [Sw]::ShowWindow($p.MainWindowHandle, 3) | Out-Null; Start-Sleep -Seconds 2 }
        $target = $null
        foreach ($try in 1..20) {
            try { $target = (Invoke-RestMethod "http://127.0.0.1:$Port/json") | Where-Object { $_.type -eq "page" } | Sort-Object { $_.url -ne "about:blank" } | Select-Object -First 1 } catch {}
            if ($target) { break }
            Start-Sleep -Seconds 1
        }
        if (-not $target) { throw "no page on the DevTools port $Port" }
        $ws = New-Object Net.WebSockets.ClientWebSocket
        $ws.ConnectAsync([Uri]$target.webSocketDebuggerUrl, [Threading.CancellationToken]::None).Wait()
        Cdp $ws "Page.navigate" @{ url = $test.url } | Out-Null
        $clock = [Diagnostics.Stopwatch]::StartNew()
        $score = ""
        while (-not $score -and $clock.Elapsed.TotalSeconds -lt $Timeout) {
            Start-Sleep -Seconds 5
            $reply = Cdp $ws "Runtime.evaluate" @{ expression = $test.done; returnByValue = $true }
            $score = [string]$reply.result.result.value
            # The page never loaded (e.g. a switch under test broke navigation): do not wait for the timeout.
            if (-not $score -and $clock.Elapsed.TotalSeconds -gt 40) {
                $at = [string](Cdp $ws "Runtime.evaluate" @{ expression = "location.href"; returnByValue = $true }).result.result.value
                if ($at -like "about:*" -or $at -like "chrome-error:*") { $score = "NOT LOADED ($at)" }
            }
        }
        if (-not $score) { $score = "TIMEOUT" }
        $size = [string](Cdp $ws "Runtime.evaluate" @{ expression = "innerWidth + 'x' + innerHeight + ' @' + devicePixelRatio"; returnByValue = $true }).result.result.value
        Write-Host ("{0} run {1}: {2}   ({3:N0} s, page {4})" -f $Bench, $run, $score, $clock.Elapsed.TotalSeconds, $size)
        $scores += $score
        if ($Details -and $Bench -eq "speedometer") {
            $js = "(() => { const l = benchmarkClient._measuredValuesList, out = {}; for (const v of l) for (const [n, s] of Object.entries(v.tests)) { const o = out[n] || (out[n] = { total: 0, sync: 0, async: 0 }); o.total += s.total / l.length; for (const step of Object.values(s.tests)) { o.sync += (step.tests.Sync || 0) / l.length; o.async += (step.tests.Async || 0) / l.length; } } return JSON.stringify(out); })()"
            [string](Cdp $ws "Runtime.evaluate" @{ expression = $js; returnByValue = $true }).result.result.value | Set-Content -Encoding UTF8 $Details
        }
        # Processor time by process kind since the start (children of the started exe only).
        $name = [IO.Path]::GetFileName($Exe)
        $cpu = @{}
        Get-CimInstance Win32_Process -Filter "Name='$name'" | Where-Object { $_.ProcessId -eq $p.Id -or $_.ParentProcessId -eq $p.Id } | ForEach-Object {
            $kind = if ($_.CommandLine -match '--type=([\w-]+)') { $Matches[1] } else { "browser" }
            $cpu[$kind] += ($_.KernelModeTime + $_.UserModeTime) / 1e7
        }
        Write-Host ("  cpu, s: " + (($cpu.GetEnumerator() | Sort-Object Name | ForEach-Object { "{0} {1:N1}" -f $_.Name, $_.Value }) -join ", "))
        $ws.Dispose()
    } finally {
        $tree = @($p) + @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$($p.Id)" | ForEach-Object { Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue })
        $p.CloseMainWindow() | Out-Null
        if (-not $p.WaitForExit(10000)) { $tree | Stop-Process -Force -ErrorAction SilentlyContinue }
        Start-Sleep -Seconds 2
    }
}
$numbers = @($scores | ForEach-Object { if ($_ -match '^[\d.]+') { [double]$Matches[0] } }) | Sort-Object
if ($numbers.Count) {
    Write-Host ("{0}: median {1:N2}, min {2:N2}, max {3:N2}, runs {4}" -f $Bench, $numbers[[int][math]::Floor(($numbers.Count - 1) / 2)], $numbers[0], $numbers[-1], $numbers.Count)
}
