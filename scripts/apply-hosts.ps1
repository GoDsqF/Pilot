$ErrorActionPreference = 'Stop'
$hostsPath = "$env:windir\System32\drivers\etc\hosts"
$startMarker = "# === DIA-DEBLOAT START (removes AI + account + telemetry + auto-update) ==="
$endMarker   = "# === DIA-DEBLOAT END ==="

# Hostnames grouped. Change this list to tune what is blocked.
$groups = [ordered]@{
  "AI backend (kills built-in assistant / Claude Code agent-server)" = @(
    "aiproxy.diabrowser.engineering",
    "ai-service.diabrowser.engineering",
    "ai-service-eval.diabrowser.engineering",
    "ai-service.staging.diabrowser.engineering",
    "webresultproxy.diabrowser.engineering",
    "websearch.diabrowser.engineering",
    "artifactcdn.diabrowser.engineering",
    "tools-cache.diabrowser.engineering",
    "mcp-proxy.anthropic.com",
    "mcp.atlassian.com",
    "api.anthropic.com"
  )
  "Account check (Atlassian SSO)" = @(
    "id.atlassian.com"
  )
  "Feature flags (LaunchDarkly - prevents remote re-gating)" = @(
    "mobile.launchdarkly.com",
    "clientstream.launchdarkly.com",
    "app.launchdarkly.com"
  )
  "Telemetry" = @(
    "otel-gateway.diabrowser.engineering",
    "o298668.ingest.us.sentry.io",
    "app.amplitude.com",
    "app.eu.amplitude.com"
  )
  "Auto-update (so patches/this block stick)" = @(
    "releases.diabrowser.com"
  )
}

# one-time backup
if (-not (Test-Path "$hostsPath.dia-backup")) { Copy-Item $hostsPath "$hostsPath.dia-backup" }

# remove any previous DIA-DEBLOAT block
$raw = Get-Content $hostsPath -Raw -ErrorAction SilentlyContinue
if ($null -eq $raw) { $raw = "" }
$pattern = "(?s)\r?\n?" + [regex]::Escape($startMarker) + ".*?" + [regex]::Escape($endMarker)
$raw = [regex]::Replace($raw, $pattern, "")

# build block (both IPv4 0.0.0.0 and IPv6 :: so AAAA lookups are blocked too)
$lines = New-Object System.Collections.Generic.List[string]
$lines.Add($startMarker)
foreach ($g in $groups.Keys) {
  $lines.Add("#  -- $g")
  foreach ($h in $groups[$g]) {
    $lines.Add(("0.0.0.0 {0}" -f $h))
    $lines.Add((":: {0}" -f $h))
  }
}
$lines.Add($endMarker)
$block = ($lines -join "`r`n")

$new = $raw.TrimEnd() + "`r`n`r`n" + $block + "`r`n"
Set-Content -Path $hostsPath -Value $new -Encoding ASCII
ipconfig /flushdns | Out-Null
Write-Host "DIA-DEBLOAT hosts block applied. Backup: $hostsPath.dia-backup"
