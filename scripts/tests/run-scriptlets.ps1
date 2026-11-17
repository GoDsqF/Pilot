# uBlock Origin scriptlets on YouTube really work, not only get injected. Hands-off, off screen:
# the page is checked over the DevTools port. Checks: the scriptlet set has every helper (classes
# like JSONPath were dropped before, so `trusted-edit-inbound-object` failed silently and YouTube
# kept reloading the player at 0:00), an inbound-object rule from the uBO lists edits
# JSON.stringify on the page, the video plays, and a link opened in a new tab gets scriptlets too.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-adblock",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\scriptlets",
    [string]$Url     = "https://www.youtube.com/watch?v=YpmJlZJX-h8",
    [int]$Port       = 9334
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
function Js($ws, [string]$expression) {
    [string](Cdp $ws "Runtime.evaluate" @{ expression = $expression; returnByValue = $true; awaitPromise = $true; userGesture = $true }).result.result.value
}

New-Item -ItemType Directory -Force $Profile | Out-Null
'{ "adblock": true }' | Set-Content -Encoding UTF8 "$Profile\settings.json"
'{ "version": 1, "tabs": [] }' | Set-Content -Encoding UTF8 "$Profile\session.json"
$log = "$Profile\logs\pilot.log"
$failed = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { Write-Host "PASS  $what" } else { Write-Host "FAIL  $what"; $script:failed++ }
}

Use-Offscreen
try {
    Start-Pilot @("--pilot-profile=$Profile", "--url=$Url", "--remote-debugging-port=$Port") $Out 8
    # Scriptlets come from the uBO release in a hidden page; wait for them and the rebuilt engine.
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $ready = $false
    while (-not $ready -and $clock.Elapsed.TotalSeconds -lt 90) {
        Start-Sleep -Seconds 2
        $text = Get-Content -Raw $log -ErrorAction SilentlyContinue
        $ready = (Test-Path "$Profile\Shield\resources-2.json") -and ($text -match "adblock: engine built")
    }
    $text = Get-Content -Raw $log
    Check (Test-Path "$Profile\Shield\resources-2.json") "scriptlets fetched (resources-2.json)"
    Check (-not ($text -match "missing helpers")) "no missing helpers in the scriptlet set"
    $resources = Get-Content -Raw "$Profile\Shield\resources-2.json" | ConvertFrom-Json
    Check ([bool]($resources | Where-Object { $_.name -eq "jsonpath.fn" })) "jsonpath.fn (a class) is in the set"

    $target = $null
    foreach ($try in 1..20) {
        try { $target = (Invoke-RestMethod "http://127.0.0.1:$Port/json") | Where-Object { $_.type -eq "page" -and $_.url -like "*youtube.com*" } | Select-Object -First 1 } catch {}
        if ($target) { break }
        Start-Sleep -Seconds 1
    }
    if (-not $target) { throw "no YouTube page on the DevTools port $Port" }
    $ws = New-Object Net.WebSockets.ClientWebSocket
    $ws.ConnectAsync([Uri]$target.webSocketDebuggerUrl, [Threading.CancellationToken]::None).Wait()
    # Scriptlets go in per navigation: reload so the page gets the full set.
    Cdp $ws "Page.reload" @{} | Out-Null
    Start-Sleep -Seconds 8
    # uBO quick-fixes: [?.attestationRequest][?.context.client.userAgent*="yahi"]+={"params":"YAHI"} (uBO renames these: the rule with "lactmilli" was dropped in 2026-11).
    $edited = Js $ws "JSON.stringify({ attestationRequest: 1, context: { client: { userAgent: 'Mozilla/5.0 (Windows NT 10.0; yahi) x' } } })"
    Write-Host "  JSON.stringify -> $edited"
    Check ($edited -match '"params":"YAHI"') "trusted-edit-inbound-object edits JSON.stringify (JSONPath works)"
    # The video plays: muted (an unfocused off-screen window gets no autoplay with sound), time goes on.
    $played = Js $ws "(async () => { const v = document.querySelector('video'); if (!v) return 'none'; v.muted = true; await v.play().catch(() => {}); const a = v.currentTime; await new Promise((r) => setTimeout(r, 6000)); return a + ' ' + v.currentTime + ' ' + v.readyState; })()"
    Write-Host "  video (start, after 6 s, readyState): $played"
    $parts = $played -split ' '
    $t2 = 0.0
    if ($parts.Count -ge 2) { [double]::TryParse($parts[1], [Globalization.NumberStyles]::Float, [Globalization.CultureInfo]::InvariantCulture, [ref]$t2) | Out-Null }
    Check ($t2 -gt 2) "the video plays (time goes on)"
    # A link opened in a new tab is a popup of the page (`adopt_popup`): it navigates before its
    # browser exists, so scriptlets must wait for it instead of being dropped (a preroll played).
    $popupUrl = "https://www.youtube.com/watch?v=jNQXAC9IVRw"
    Js $ws "window.open('$popupUrl', '_blank') ? 'opened' : 'blocked'" | Out-Null
    $popup = $null
    foreach ($try in 1..20) {
        Start-Sleep -Seconds 1
        try { $popup = (Invoke-RestMethod "http://127.0.0.1:$Port/json") | Where-Object { $_.type -eq "page" -and $_.url -like "*jNQXAC9IVRw*" } | Select-Object -First 1 } catch {}
        if ($popup) { break }
    }
    Check ([bool]$popup) "link opened in a new tab (popup)"
    if ($popup) {
        Start-Sleep -Seconds 6
        $pws = New-Object Net.WebSockets.ClientWebSocket
        $pws.ConnectAsync([Uri]$popup.webSocketDebuggerUrl, [Threading.CancellationToken]::None).Wait()
        $edited = Js $pws "JSON.stringify({ attestationRequest: 1, context: { client: { userAgent: 'Mozilla/5.0 (Windows NT 10.0; yahi) x' } } })"
        Write-Host "  popup JSON.stringify -> $edited"
        Check ($edited -match '"params":"YAHI"') "scriptlets work in the popup tab without a reload"
        # The first navigation is redone via about:blank: the window stays the same, opener kept.
        $opener = Js $pws "String(!!window.opener && window.opener.location.href.includes('youtube.com'))"
        Check ($opener -eq "true") "popup keeps window.opener"
        $pws.Dispose()
    }
    Save-Window "end"
    $ws.Dispose()
} catch { Write-Host "STOPPED: $_"; $failed++ }
Stop-Pilot
Remove-Item Env:PILOT_TEST_OFFSCREEN, Env:PILOT_TEST_INPUT -ErrorAction SilentlyContinue
if ($failed) { Write-Host "$failed FAILED" } else { Write-Host "ALL PASSED" }
