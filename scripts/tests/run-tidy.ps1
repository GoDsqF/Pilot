# Smart tab cleanup (tidy.rs): a prepared session where usage clock is far ahead of some tabs.
# Expected in the archive: example.com, rust-lang.org; step 4 brings Rust back as a tab. Kept: active, pinned, both google.com tabs
# (mail.google.com used recently), wikipedia (site visited recently). Posted input only.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-tidy",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\tidy"
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Add-Type 'using System; using System.Runtime.InteropServices; public static class Client { [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; } [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r); }' -ErrorAction SilentlyContinue
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
New-Item -ItemType Directory $Profile | Out-Null
@'
{ "version": 1, "active": 0, "clock": 1000000,
  "sites": { "wikipedia.org": 999500 },
  "tabs": [
  { "url": "https://duckduckgo.com/", "title": "DuckDuckGo", "used": 0 },
  { "url": "https://news.ycombinator.com/", "title": "Hacker News", "used": 0,
    "pin": { "url": "https://news.ycombinator.com/", "title": "Hacker News" } },
  { "url": "https://example.com/", "title": "Example Domain", "used": 0 },
  { "url": "https://docs.google.com/", "title": "Google Docs", "used": 0 },
  { "url": "https://mail.google.com/", "title": "Gmail", "used": 999000 },
  { "url": "https://www.wikipedia.org/", "title": "Wikipedia", "used": 0 },
  { "url": "https://www.rust-lang.org/", "title": "Rust", "used": 0 } ] }
'@ | Set-Content -Encoding UTF8 "$Profile\session.json"

try {
    Start-Pilot @("--pilot-profile=$Profile") $Out 4 "$Out.log"
    Step "1-start" 3000
    $s = Get-PilotScale
    $r = New-Object Client+RECT
    [Client]::GetClientRect((Get-PilotProcess).MainWindowHandle, [ref]$r) | Out-Null
    # Archive row: bottom of the sidebar (padding 10 + half a row 17, DIP).
    $y = [int]($r.B - 27 * $s)
    Post-Click ([int](120 * $s)) $y
    Step "2-archive" 800
    Post-Key 0x1B
    Step "3-closed" 500
    # Again, and click the first entry (Rust): it opens as a tab and leaves the archive.
    $h = $r.B / $s
    $top = [Math]::Max($h * 0.12, 44)
    Post-Click ([int](120 * $s)) $y
    Step "4-reopened" 800
    Post-Move ([int]($r.R / 2)) ([int](($top + 163) * $s))
    Start-Sleep -Milliseconds 200
    Post-Click ([int]($r.R / 2)) ([int](($top + 163) * $s))
    Step "5-restored" 4000
    # The term: "7 days" chip (60 DIP left of the panel center, 77 below its top).
    Post-Click ([int](120 * $s)) $y
    Start-Sleep -Milliseconds 800
    Post-Move ([int]($r.R / 2 - 60 * $s)) ([int](($top + 77) * $s))
    Start-Sleep -Milliseconds 200
    Post-Click ([int]($r.R / 2 - 60 * $s)) ([int](($top + 77) * $s))
    Step "6-seven-days" 600
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
Write-Host "--- session.json"
Get-Content -Encoding UTF8 "$Profile\session.json"
Write-Host "--- archive.json"
Get-Content -Encoding UTF8 "$Profile\archive.json" -ErrorAction SilentlyContinue
Write-Host "--- settings.json (expect tidy_hours 168)"
Get-Content -Encoding UTF8 "$Profile\settings.json" -ErrorAction SilentlyContinue
