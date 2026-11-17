# A page answered by its service worker from the navigation preload response, as YouTube's app shell
# does (signed in, `pp=` in video links): the preload request keeps its tracking parameters, else it
# is redirected, the worker gets no usable response and the page stays empty (shield.rs, engine.rs).
# Hands-off, off screen, over the DevTools port.
# Server: WSL `python3 scripts/tests/serve.py` (pages on 127.0.0.1:8765 and /redirect?to=...).
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-adblock",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\sw-preload",
    [int]$Port       = 9342
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
$ErrorActionPreference = "Stop"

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
# Where the tab ends up after going to $url.
function Land($ws, [string]$url) {
    Cdp $ws "Page.navigate" @{ url = $url } | Out-Null
    Start-Sleep -Milliseconds 1500
    [string](Cdp $ws "Runtime.evaluate" @{ expression = "location.href"; returnByValue = $true }).result.result.value
}

$failed = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { Write-Host "PASS  $what" } else { Write-Host "FAIL  $what"; $script:failed++ }
}
# Lists do not see `localhost`: the test site gets a name.
$site = "http://clean.example:8765"
$log = "$Profile\logs\pilot.log"

function Open([string]$settings) {
    New-Item -ItemType Directory -Force $Profile | Out-Null
    $settings | Set-Content -Encoding UTF8 "$Profile\settings.json"
    '{ "version": 1, "tabs": [] }' | Set-Content -Encoding UTF8 "$Profile\session.json"
    Start-Pilot @("--pilot-profile=$Profile", "--url=$site/tabs-test.html", "--remote-debugging-port=$Port",
        "--host-resolver-rules=`"MAP clean.example 127.0.0.1`"", "--no-proxy-server",
        "--unsafely-treat-insecure-origin-as-secure=$site") $Out 8
    # The engine is rebuilt from the lists when they are new: wait for it.
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while ($clock.Elapsed.TotalSeconds -lt 90 -and -not ((Get-Content -Raw $log -ErrorAction SilentlyContinue) -match "adblock: engine (built|loaded)")) { Start-Sleep -Seconds 2 }
    $target = $null
    foreach ($try in 1..20) {
        try { $target = (Invoke-RestMethod "http://127.0.0.1:$Port/json") | Where-Object { $_.type -eq "page" -and $_.url -like "$site*" } | Select-Object -First 1 } catch {}
        if ($target) { break }
        Start-Sleep -Seconds 1
    }
    if (-not $target) { throw "no test page on the DevTools port $Port (is scripts/tests/serve.py running?)" }
    $ws = New-Object Net.WebSockets.ClientWebSocket
    $ws.ConnectAsync([Uri]$target.webSocketDebuggerUrl, [Threading.CancellationToken]::None).Wait()
    $ws
}

Use-Offscreen
try {
    $ws = Open '{ "adblock": true }'
    Land $ws "$site/sw-preload/index.html" | Out-Null
    Start-Sleep -Seconds 2
    $title = [string](Cdp $ws "Runtime.evaluate" @{ expression = "document.title"; returnByValue = $true }).result.result.value
    Check ($title -eq "sw-preload: ready") "the service worker is installed ($title)"
    $at = Land $ws "$site/sw-preload/page.html?fbclid=abc&id=7"
    $title = [string](Cdp $ws "Runtime.evaluate" @{ expression = "document.title + ' / ' + document.body.innerText"; returnByValue = $true }).result.result.value
    Write-Host "  -> $at : $title"
    Check ($title.StartsWith("preload-ok")) "the worker gets the preload response and the page shows"
    $at = Land $ws "$site/sw-preload/page.html?id=7"
    $title = [string](Cdp $ws "Runtime.evaluate" @{ expression = "document.title"; returnByValue = $true }).result.result.value
    Check ($title -eq "preload-ok") "without tracking parameters too"
    $ws.Dispose()
} catch { Write-Host "STOPPED: $_"; $failed++ }
Stop-Pilot
Remove-Item Env:PILOT_TEST_OFFSCREEN, Env:PILOT_TEST_INPUT -ErrorAction SilentlyContinue
if ($failed) { Write-Host "$failed FAILED"; exit 1 } else { Write-Host "ALL PASSED" }
