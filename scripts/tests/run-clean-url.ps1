# Tracking parameters are cut from the address of a page (shield.rs `Verdict::Clean`): click ids
# from the uBlock Origin lists (fbclid, gclid, yclid...), campaign marks utm_* (Pilot's own rules),
# also when a server adds them while redirecting. With the blocker off the address stays as is.
# Hands-off, off screen, over the DevTools port.
# Server: WSL `python3 scripts/tests/serve.py` (pages on 127.0.0.1:8765 and /redirect?to=...).
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-adblock",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\clean-url",
    [int]$Port       = 9338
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
        "--host-resolver-rules=`"MAP clean.example 127.0.0.1`"", "--no-proxy-server") $Out 8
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
    $at = Land $ws "$site/tabs-test.html?id=7&utm_source=mail&fbclid=abc&utm_medium=x&yclid=1&color=red#top"
    Write-Host "  -> $at"
    Check ($at -eq "$site/tabs-test.html?id=7&color=red#top") "utm_*, fbclid, yclid are cut, the rest of the address is kept"
    $at = Land $ws "$site/tabs-test.html?gclid=1"
    Check ($at -eq "$site/tabs-test.html") "only a tracking parameter: no '?' left"
    $to = [Uri]::EscapeDataString("/tabs-test.html?gclid=1&utm_campaign=sale&keep=2")
    $at = Land $ws "$site/redirect?to=$to"
    Write-Host "  -> $at"
    Check ($at -eq "$site/tabs-test.html?keep=2") "parameters added by a redirect are cut too"
    $at = Land $ws "$site/tabs-test.html?id=7&source=utm_source"
    Check ($at -eq "$site/tabs-test.html?id=7&source=utm_source") "an address without tracking parameters is untouched"
    Check ((Get-Content -Raw $log) -match "tracking parameters removed, clean\.example") "the journal names the site and the count"
    $ws.Dispose()
    Stop-Pilot

    $ws = Open '{ "adblock": false }'
    $at = Land $ws "$site/tabs-test.html?id=7&utm_source=mail&fbclid=abc"
    Check ($at -eq "$site/tabs-test.html?id=7&utm_source=mail&fbclid=abc") "blocker off: the address stays as is"
    $ws.Dispose()
} catch { Write-Host "STOPPED: $_"; $failed++ }
Stop-Pilot
Remove-Item Env:PILOT_TEST_OFFSCREEN, Env:PILOT_TEST_INPUT -ErrorAction SilentlyContinue
if ($failed) { Write-Host "$failed FAILED"; exit 1 } else { Write-Host "ALL PASSED" }
