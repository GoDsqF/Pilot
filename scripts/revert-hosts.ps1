$ErrorActionPreference = 'Stop'
$hostsPath = "$env:windir\System32\drivers\etc\hosts"
$startMarker = "# === DIA-DEBLOAT START (removes AI + account + telemetry + auto-update) ==="
$endMarker   = "# === DIA-DEBLOAT END ==="
$raw = Get-Content $hostsPath -Raw
$pattern = "(?s)\r?\n?" + [regex]::Escape($startMarker) + ".*?" + [regex]::Escape($endMarker)
$raw = [regex]::Replace($raw, $pattern, "")
Set-Content -Path $hostsPath -Value ($raw.TrimEnd() + "`r`n") -Encoding ASCII
ipconfig /flushdns | Out-Null
Write-Host "DIA-DEBLOAT hosts block removed."
