# Use a bundle built with the Pilot CEF time-zone patches. Serve scripts/tests/pages
# with python -m http.server 8765; the test uses 127.0.0.1 and localhost as separate sites.
param([int]$SitePort = 8765, [int]$Port = 9355)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
$ErrorActionPreference = "Stop"
$site = "http://127.0.0.1:$SitePort/site-time-zone.html"
$systemOffset = [int][TimeZoneInfo]::Local.GetUtcOffset([DateTime]::Now).TotalMinutes
$shift = 480 - $systemOffset
if ($shift -eq 0) { throw "Test on a system with a time zone other than UTC+08:00." }
function Check-Clocks([string]$url, [int]$offset, [string]$zone = "") {
    $pages = Invoke-RestMethod "http://127.0.0.1:$Port/json"
    $targets = @($pages | Where-Object { $_.type -eq "page" -and $_.url -eq $url })
    if ($targets.Count -ne 1) { throw "Expected one page for ${url}; found $($targets.Count)" }
    $ws = New-Object Net.WebSockets.ClientWebSocket
    $deadline = [Threading.CancellationTokenSource]::new(10000)
    try {
        $ws.ConnectAsync([Uri]$targets[0].webSocketDebuggerUrl, $deadline.Token).GetAwaiter().GetResult() | Out-Null
        $json = @{
            id = 1; method = "Runtime.evaluate"
            params = @{ expression = "probeClocks()"; awaitPromise = $true; returnByValue = $true }
        } | ConvertTo-Json -Compress
        $now = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
        $bytes = [Text.Encoding]::UTF8.GetBytes($json)
        $ws.SendAsync([ArraySegment[byte]]::new($bytes), "Text", $true, $deadline.Token).GetAwaiter().GetResult() | Out-Null
        $buffer = New-Object byte[] 16384
        $reply = $ws.ReceiveAsync([ArraySegment[byte]]::new($buffer), $deadline.Token).GetAwaiter().GetResult()
        $value = [Text.Encoding]::UTF8.GetString($buffer, 0, $reply.Count) | ConvertFrom-Json
        if ($value.error -or $value.result.exceptionDetails) { throw ($value | ConvertTo-Json -Depth 8) }
        $clocks = $value.result.result.value
        $sources = @("initial script", "window", "sandboxed iframe", "worker", "cross-site iframe")
        if ($clocks.Count -ne $sources.Count) { throw "Missing clock readings from $url" }
        if (!$zone) { $zone = $clocks[0].zone }
        for ($i = 0; $i -lt $sources.Count; $i++) {
            $clock = $clocks[$i]
            if ($clock.zone -ne $zone -or $clock.offset -ne $offset -or
                [Math]::Abs($clock.epoch - $now) -gt 20000) {
                throw "$($sources[$i]) in ${url}: expected $zone / $offset and real epoch; got $($clock | ConvertTo-Json -Compress)"
            }
            Write-Host "PASS $($sources[$i]): $($clock.zone), $($clock.offset) minutes"
        }
    } finally {
        $ws.Dispose()
        $deadline.Dispose()
    }
}

Use-Offscreen
try {
    foreach ($space in 0, 1) {
        $profile = Join-Path $env:TEMP "pilot-site-tz-$([Guid]::NewGuid())"
        New-Item -ItemType Directory -Path $profile | Out-Null
        @{
            active = $space
            space = $space
            spaces = @(
                @{ id = 0; name = "System zone"; active = 0 },
                @{ id = 7; name = "Singapore"; active = 1; site_time_offset_minutes = $shift }
            )
            tabs = @(@{ url = "${site}?system" }, @{ url = "${site}?singapore"; space = 1 })
        } | ConvertTo-Json -Depth 5 | Set-Content -Encoding UTF8 "$profile\session.json"
        Start-Pilot @("--pilot-profile=$profile", "--remote-debugging-port=$Port", "--no-proxy-server", "--site-per-process") $profile 6
        if ($space -eq 0) {
            Check-Clocks "${site}?system" (-$systemOffset)
        } else {
            Check-Clocks "${site}?singapore" -480 "Asia/Singapore"
        }
        Stop-Pilot
    }
} finally {
    Stop-Pilot
    Remove-Item Env:PILOT_TEST_OFFSCREEN, Env:PILOT_TEST_INPUT -ErrorAction SilentlyContinue
}
