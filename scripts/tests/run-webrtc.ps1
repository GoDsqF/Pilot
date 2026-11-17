# WebRTC must not give a site the addresses of this PC (settings: "Скрывать IP-адрес в звонках",
# engine.rs set_hide_ip). A page asks WebRTC for its connection candidates through public STUN
# servers, the way leak tests do. Hands-off, off screen, over the DevTools port.
# The addresses themselves are never read or printed: the page only counts candidates by kind.
#   run 1 (setting off)  — the check itself works: candidates with addresses do appear;
#   run 2 (default)      — none of them: no host address, no address seen by the STUN server.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-webrtc",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\webrtc",
    [string]$Url     = "https://example.com/",
    [int]$Port       = 9336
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

# Candidates by kind: "<type>/<protocol>/<what stands in place of the address>".
#   name    — a random *.local name instead of the address (Chromium hides local addresses so);
#   local   — an address of the home network; public — the address the internet sees.
$probe = @'
(async () => {
  const pc = new RTCPeerConnection({ iceServers: [{ urls: ["stun:stun.l.google.com:19302", "stun:stun.cloudflare.com:3478"] }] });
  const kinds = {};
  pc.onicecandidate = (event) => {
    const c = event.candidate;
    if (!c || !c.candidate) return;
    const a = (c.address || c.candidate.split(" ")[4] || "").toLowerCase();
    const local = /^(10\.|192\.168\.|172\.(1[6-9]|2\d|3[01])\.|169\.254\.|100\.(6[4-9]|[7-9]\d|1[01]\d|12[0-7])\.|f[cd][0-9a-f]{2}:|fe80:)/;
    const what = a.endsWith(".local") ? "name" : local.test(a) ? "local" : a ? "public" : "none";
    const key = `${c.type}/${c.protocol}/${what}`;
    kinds[key] = (kinds[key] || 0) + 1;
  };
  pc.createDataChannel("probe");
  await pc.setLocalDescription(await pc.createOffer());
  await new Promise((done) => {
    pc.onicegatheringstatechange = () => pc.iceGatheringState === "complete" && done();
    setTimeout(done, 10000);
  });
  pc.close();
  return JSON.stringify(kinds);
})()
'@

$failed = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { Write-Host "PASS  $what" } else { Write-Host "FAIL  $what"; $script:failed++ }
}

function Candidates([string]$settings) {
    Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force $Profile | Out-Null
    $settings | Set-Content -Encoding UTF8 "$Profile\settings.json"
    '{ "version": 1, "tabs": [] }' | Set-Content -Encoding UTF8 "$Profile\session.json"
    try {
        Start-Pilot @("--pilot-profile=$Profile", "--url=$Url", "--remote-debugging-port=$Port") $Out 8
        $target = $null
        foreach ($try in 1..20) {
            try { $target = (Invoke-RestMethod "http://127.0.0.1:$Port/json") | Where-Object { $_.type -eq "page" -and $_.url -like "$Url*" } | Select-Object -First 1 } catch {}
            if ($target) { break }
            Start-Sleep -Seconds 1
        }
        if (-not $target) { throw "no page on the DevTools port $Port" }
        $ws = New-Object Net.WebSockets.ClientWebSocket
        $ws.ConnectAsync([Uri]$target.webSocketDebuggerUrl, [Threading.CancellationToken]::None).Wait()
        $reply = Cdp $ws "Runtime.evaluate" @{ expression = $probe; returnByValue = $true; awaitPromise = $true }
        $ws.Dispose()
        return [string]$reply.result.result.value
    } finally {
        Stop-Pilot
    }
}
function Count([string]$json, [string]$pattern) {
    $n = 0
    ($json | ConvertFrom-Json).PSObject.Properties | Where-Object { $_.Name -match $pattern } | ForEach-Object { $n += $_.Value }
    $n
}

Use-Offscreen
try {
    $open = Candidates '{ "adblock": false, "hide_ip": false }'
    Write-Host "  setting off: $open"
    $seen = Count $open "/(public|local)$"
    if ($seen -eq 0) { Write-Host "NOTE  no address even with the setting off (STUN unreachable from here?): run 2 proves less" }
    else { Check $true "the check works: with the setting off the page gets $seen candidate(s) with an address" }

    $hidden = Candidates '{ "adblock": false }'
    Write-Host "  default:     $hidden"
    Check ((Count $hidden "/(public|local)$") -eq 0) "default settings: no candidate carries an address of this PC"
    Check ((Count $hidden "^srflx/") -eq 0) "default settings: nothing went to the STUN servers past the proxy"
} catch { Write-Host "STOPPED: $_"; $failed++ }
Remove-Item Env:PILOT_TEST_OFFSCREEN, Env:PILOT_TEST_INPUT -ErrorAction SilentlyContinue
if ($failed) { Write-Host "$failed FAILED"; exit 1 } else { Write-Host "ALL PASSED" }
