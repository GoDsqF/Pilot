# Run a local HTTP server in scripts/tests/pages (python -m http.server 8765).
# Use a fresh profile and a single origin to test both Spaces and the shared favorite.
param(
    [string]$Profile,
    [string]$Out = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\space-storage",
    [string]$Site = "http://127.0.0.1:8765",
    [int]$Port = 9354
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
$ErrorActionPreference = "Stop"
if (-not $Profile) { $Profile = Join-Path $env:TEMP "pilot-space-storage-$([Guid]::NewGuid())" }
if (Test-Path $Profile) { throw "Use a fresh profile: $Profile" }
New-Item -ItemType Directory -Path $Profile | Out-Null
$main = "$Site/tabs-test.html?main"
$work = "$Site/tabs-test.html?work"
$favorite = "$Site/tabs-test.html?favorite"
@{
    active = 1
    spaces = @(@{name = "Main"; active = 1}, @{name = "Work"; active = 2})
    tabs = @(
        @{url = $favorite; pin = @{url = $favorite; title = "Favorite"; favorite = $true}},
        @{url = $main},
        @{url = $work; space = 1}
    )
} | ConvertTo-Json -Depth 6 | Set-Content -Encoding UTF8 "$Profile\session.json"

function Evaluate([string]$url, [string]$expression) {
    $pages = Invoke-RestMethod "http://127.0.0.1:$Port/json"
    $targets = @($pages | Where-Object { $_.type -eq "page" -and $_.url -eq $url })
    if ($targets.Count -ne 1) { throw "Expected one page for ${url}; found $($targets.Count)" }
    $ws = New-Object Net.WebSockets.ClientWebSocket
    $deadline = [Threading.CancellationTokenSource]::new(5000)
    try {
        $ws.ConnectAsync([Uri]$targets[0].webSocketDebuggerUrl, $deadline.Token).GetAwaiter().GetResult() | Out-Null
        $json = @{ id = 1; method = "Runtime.evaluate"; params = @{ expression = $expression; returnByValue = $true } } | ConvertTo-Json -Compress
        $bytes = [Text.Encoding]::UTF8.GetBytes($json)
        $ws.SendAsync([ArraySegment[byte]]::new($bytes), "Text", $true, $deadline.Token).GetAwaiter().GetResult() | Out-Null
        $buffer = New-Object byte[] 65536
        $reply = $ws.ReceiveAsync([ArraySegment[byte]]::new($buffer), $deadline.Token).GetAwaiter().GetResult()
        $value = [Text.Encoding]::UTF8.GetString($buffer, 0, $reply.Count) | ConvertFrom-Json
        if ($value.error -or $value.result.exceptionDetails) { throw ($value | ConvertTo-Json -Depth 8) }
        $value.result.result.value
    } finally {
        $ws.Dispose()
        $deadline.Dispose()
    }
}

function Check([string]$url, [string]$account) {
    $actual = Evaluate $url "JSON.stringify([document.cookie, localStorage.getItem('space-account')])"
    $expected = if ($account) { '["space_account=' + $account + '","' + $account + '"]' } else { '["",null]' }
    if ($actual -ne $expected) { throw "$url returned $actual; expected $expected" }
    Write-Host "PASS $url storage: $actual"
}

function Set-Account([string]$url, [string]$account) {
    Evaluate $url "document.cookie = 'space_account=$account; Max-Age=3600; Path=/'; localStorage.setItem('space-account', '$account')" | Out-Null
    Check $url $account
}

function Select-Space([int]$index) {
    $scale = Get-PilotScale
    $rect = New-Object W+RECT
    [W]::GetWindowRect((Get-PilotProcess).MainWindowHandle, [ref]$rect) | Out-Null
    $center = ((10 + 34 + 4) + (260 - 10 - 2 * 38)) / 2
    Post-Click ([int](($center - (2 * 18 + 26) / 2 + 18 * $index + 9) * $scale)) ([int]($rect.B - $rect.T - 27 * $scale))
    Start-Sleep -Milliseconds 1500
}

function Open-Favorite {
    $scale = Get-PilotScale
    Post-Click ([int](40 * $scale)) ([int](52 * $scale))
    Start-Sleep -Milliseconds 1500
}

Use-Offscreen
try {
    Start-Pilot @("--pilot-profile=$Profile", "--remote-debugging-port=$Port", "--no-proxy-server") $Out 6
    Set-Account $main "main"
    Open-Favorite
    Check $favorite "main"
    Select-Space 1
    Check $work ""
    Set-Account $work "work"
    Open-Favorite
    Check $favorite "work"
    Select-Space 0
    Check $favorite "main"
    Stop-Pilot

    Start-Pilot @("--pilot-profile=$Profile", "--remote-debugging-port=$Port", "--no-proxy-server") $Out 6
    Check $favorite "main"
    Select-Space 1
    Check $favorite "work"
} finally {
    Stop-Pilot
    Remove-Item Env:PILOT_TEST_OFFSCREEN, Env:PILOT_TEST_INPUT -ErrorAction SilentlyContinue
}
