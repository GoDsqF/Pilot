# Downloads a page assembles itself (nexusmods.com "resumable download": the file goes to the origin
# private file system, then <a download> without an extension). Chromium types such a blob
# text/plain and named archives "<name>.txt"; Pilot names them by content. Off screen, DevTools port.
# Serve scripts/tests/pages on 8765 first (python3 scripts/tests/serve.py 8765 in that folder).
param(
    [string]$Pages = "http://localhost:8765",
    [string]$Exe   = "$(Split-Path (Split-Path $PSScriptRoot))\target\bundle\pilot.exe",
    [int]$Port     = 9363
)
$ErrorActionPreference = "Stop"
$env:PILOT_EXE = $Exe
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
$site = "$Pages/opfs-download.html"
$profile = Join-Path $env:TEMP "pilot-blob-download-$([Guid]::NewGuid())"
New-Item -ItemType Directory -Path "$profile\dl" | Out-Null
@{ download_folder = "$profile\dl" } | ConvertTo-Json | Set-Content -Encoding UTF8 "$profile\settings.json"
@{ tabs = @(@{ url = $site }) } | ConvertTo-Json -Depth 5 | Set-Content -Encoding UTF8 "$profile\session.json"

function Evaluate([string]$expression, [string]$method = "Runtime.evaluate") {
    $targets = Invoke-RestMethod "http://127.0.0.1:$Port/json"
    $target = $targets | Where-Object { $_.type -eq "page" -and $_.url -eq $site } | Select-Object -First 1
    if (!$target) { throw "the test page is not open" }
    $ws = New-Object Net.WebSockets.ClientWebSocket
    $timeout = [Threading.CancellationTokenSource]::new(10000)
    try {
        $ws.ConnectAsync([Uri]$target.webSocketDebuggerUrl, $timeout.Token).GetAwaiter().GetResult() | Out-Null
        $params = if ($method -eq "Page.navigate") { @{ url = $expression } } else { @{ expression = $expression; awaitPromise = $true; returnByValue = $true; userGesture = $true } }
        $json = @{ id = 1; method = $method; params = $params } | ConvertTo-Json -Compress
        $bytes = [Text.Encoding]::UTF8.GetBytes($json)
        $ws.SendAsync([ArraySegment[byte]]::new($bytes), "Text", $true, $timeout.Token).GetAwaiter().GetResult() | Out-Null
        $buffer = New-Object byte[] 16384
        $reply = $ws.ReceiveAsync([ArraySegment[byte]]::new($buffer), $timeout.Token).GetAwaiter().GetResult()
        $text = [Text.Encoding]::UTF8.GetString($buffer, 0, $reply.Count)
        if ($text -match '"exceptionDetails"') { throw "$expression failed: $text" }
    } finally { $ws.Dispose(); $timeout.Dispose() }
}

$cases = @(
    @{ run = "viaOpfs('a1', 'a211fa4d-eb1a-4f5c-b14c-b95d7584a834')"; expect = "a211fa4d-eb1a-4f5c-b14c-b95d7584a834.zip" },
    @{ run = "viaText('notes')"; expect = "notes.txt" },
    @{ run = "viaOpfs('a2', 'Mod 1.0.zip')"; expect = "Mod 1.0.zip" }
)
$failed = 0
Use-Offscreen
try {
    Start-Pilot @("--pilot-profile=$profile", "--remote-debugging-port=$Port", "--no-proxy-server") $profile 6
    foreach ($case in $cases) {
        # One download per page load: Chromium asks before a page's second automatic download, and only
        # a navigation from the browser side (not location.reload()) starts the count again.
        Evaluate $site "Page.navigate"
        Start-Sleep -Milliseconds 1500
        Evaluate $case.run
        $deadline = (Get-Date).AddSeconds(8)
        while (!(Test-Path -LiteralPath "$profile\dl\$($case.expect)") -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 200 }
        if (Test-Path -LiteralPath "$profile\dl\$($case.expect)") { Write-Host "PASS $($case.run) -> $($case.expect)" }
        else { Write-Host "FAIL $($case.run): expected $($case.expect)"; $failed++ }
    }
} finally {
    Stop-Pilot | Out-Null
    Remove-Item Env:PILOT_TEST_OFFSCREEN, Env:PILOT_TEST_INPUT, Env:PILOT_EXE -ErrorAction SilentlyContinue
}
Get-ChildItem "$profile\dl" | ForEach-Object { Write-Host "  file: $($_.Name) ($($_.Length) bytes)" }
if ($failed) { Write-Host "$failed FAILED"; exit 1 }
Write-Host "ALL PASS"
