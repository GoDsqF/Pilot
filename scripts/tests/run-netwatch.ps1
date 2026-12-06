# What a fresh Pilot sends to the network on its own: no site is open (about:blank), nobody touches
# it. The script lists HTTP requests, DNS lookups and speculative connections from the NetLog.
# Hands-off, off screen. Fails when a host outside the allowed list shows up (telemetry and other
# background services of Chromium). Addresses of this PC are never printed: only names of servers.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-netwatch",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\netwatch",
    [int]$Seconds    = 200,
    # A NetLog recorded earlier: only list it.
    [string]$NetLog  = "",
    [switch]$ShowUrls
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
$ErrorActionPreference = "Stop"

# Pilot's own traffic: filter lists of the blocker and uBlock Origin scriptlets (shield.rs).
$allowed = @(
    "ublockorigin.github.io", "ublockorigin.pages.dev", "easylist.to", "raw.githubusercontent.com",
    "cdn.jsdelivr.net", "pgl.yoyo.org", "filters.adtidy.org", "adguardteam.github.io",
    "easylist-downloads.adblockplus.org", "malware-filter.gitlab.io", "secure.fanboy.co.nz",
    "api.github.com",
    # Encrypted DNS: Chromium asks the DNS servers Windows already uses (Cloudflare, Google...)
    # whether they take queries over HTTPS. Same servers as before, only encrypted.
    "chrome.cloudflare-dns.com", "dns.google", "doh.opendns.com", "dns.quad9.net", "doh.cleanbrowsing.org"
)
# Kept on purpose, listed apart: updates of Chromium's parts (revoked certificates, the DRM
# module...) from Google's update servers. See docs/SECURITY.md.
$updates = @("update.googleapis.com", "gvt1.com", "dl.google.com")

if (-not $NetLog) {
    Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force $Profile | Out-Null
    '{ "version": 1, "tabs": [] }' | Set-Content -Encoding UTF8 "$Profile\session.json"
    $NetLog = "$Profile\netlog.json"
    Use-Offscreen
    try {
        Start-Pilot @("--pilot-profile=$Profile", "--url=about:blank", "--log-net-log=$NetLog") $Out 8
        Write-Host "watching the network for $Seconds s..."
        Start-Sleep -Seconds $Seconds
    } finally {
        Stop-Pilot
    }
    Start-Sleep -Seconds 2
}

# NetLog: the first line holds the constants, then one event per line.
$reader = [IO.StreamReader]::new($NetLog)
$first = $reader.ReadLine().TrimEnd(",")
$types = ($first + "}" | ConvertFrom-Json).constants.logEventTypes
$startJob = [string]$types.URL_REQUEST_START_JOB
$resolve = [string]$types.HOST_RESOLVER_MANAGER_REQUEST
$preconnect = [string]$types.HTTP_STREAM_JOB_CONTROLLER
$hosts = @{}
$paths = @{}
function Seen([string]$name, [string]$how) {
    $name = $name.ToLowerInvariant()
    if (-not $hosts.ContainsKey($name)) { $hosts[$name] = @{} }
    $hosts[$name][$how] = 1 + [int]$hosts[$name][$how]
}
while ($null -ne ($line = $reader.ReadLine())) {
    if ($line.EndsWith("`"type`":$startJob},") -or $line.EndsWith("`"type`":$startJob}")) {
        if ($line -match '"url":"([a-z]+)://([^/"?:]+)(:\d+)?([^"?]*)') {
            if ($Matches[1] -in "http", "https", "ws", "wss") {
                Seen $Matches[2] "request"
                $paths["$($Matches[1])://$($Matches[2])$($Matches[4])"] = 1
            }
        }
    } elseif ($line.EndsWith("`"type`":$resolve},") -or $line.EndsWith("`"type`":$resolve}")) {
        if ($line -match '"host":"(?:[a-z]+://)?([^/":]+)') { Seen $Matches[1] "dns" }
    } elseif ($line.EndsWith("`"type`":$preconnect},") -or $line.EndsWith("`"type`":$preconnect}")) {
        if ($line -match '"is_preconnect":true' -and $line -match '"url":"https?://([^/"?:]+)') {
            Seen $Matches[1] "preconnect"
        }
    }
}
$reader.Close()

$failed = 0
Write-Host ("hosts contacted with no site open: {0}" -f $hosts.Count)
foreach ($name in ($hosts.Keys | Sort-Object)) {
    # Names of this PC and its network are not servers.
    $local = $name -in "localhost", "127.0.0.1", "wpad" -or $name -notmatch "\."
    if ($local) { continue }
    $mark = if ($allowed | Where-Object { $name -eq $_ -or $name.EndsWith(".$_") }) { "ok  " }
        elseif ($updates | Where-Object { $name -eq $_ -or $name.EndsWith(".$_") }) { "upd " }
        else { "FAIL" }
    $how = ($hosts[$name].GetEnumerator() | ForEach-Object { "$($_.Key) x$($_.Value)" }) -join ", "
    Write-Host ("{0}  {1,-44} {2}" -f $mark, $name, $how)
    if ($mark -eq "FAIL") { $failed++ }
}
if ($ShowUrls) { $paths.Keys | Sort-Object | ForEach-Object { Write-Host "  $_" } }
if ($failed) { Write-Host "FAILED: $failed host(s) outside Pilot's own list"; exit 1 }
Write-Host "OK: only Pilot's own downloads (ok) and Chromium component updates (upd)"
