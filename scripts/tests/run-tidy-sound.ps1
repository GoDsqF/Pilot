# Smart cleanup keeps a tab that plays sound. PILOT_TIDY_HOUR=1: an "hour" is a second, the term
# (12 h) is 12 s. Tab 1 plays a quiet tone, then tab 3 is selected; tab 2 (silent) must go to the
# archive, tab 1 must stay. Posted input only.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-tidy-sound",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\tidy-sound",
    # Control run: no click, no sound — tab 1 must go too.
    [switch]$Silent
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
New-Item -ItemType Directory $Profile | Out-Null
@'
{ "version": 1, "active": 0, "tabs": [
  { "url": "$(([uri](Split-Path (Split-Path $PSScriptRoot))).AbsoluteUri)/scripts/tests/pages/audio-test.html", "title": "Audio test" },
  { "url": "https://example.com/", "title": "Example Domain" },
  { "url": "https://www.wikipedia.org/", "title": "Wikipedia" } ] }
'@ | Set-Content -Encoding UTF8 "$Profile\session.json"

$env:PILOT_TIDY_HOUR = "1"
try {
    Start-Pilot @("--pilot-profile=$Profile") $Out 4 "$Out.log"
    $s = Get-PilotScale
    if (-not $Silent) { Post-Click ([int](700 * $s)) ([int](400 * $s)) }
    Step "1-playing" 1500
    # Sidebar rows (DIP): new tab 47, then 87, 123, 159.
    Post-Click ([int](120 * $s)) ([int](159 * $s)); Step "2-third" 20000
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
Remove-Item Env:PILOT_TIDY_HOUR
Write-Host "--- tabs left (expect audio-test and wikipedia; -Silent: only wikipedia)"
(Get-Content -Raw -Encoding UTF8 "$Profile\session.json" | ConvertFrom-Json).tabs | ForEach-Object { $_.url }
Write-Host "--- archive (expect example.com)"
Get-Content -Encoding UTF8 "$Profile\archive.json" -ErrorAction SilentlyContinue
