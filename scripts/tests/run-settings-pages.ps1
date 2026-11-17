# Settings window layout (ui.rs settings_panel): sections on the left, every section screenshotted;
# -RecordX/-RecordY (points): the "+" of a shortcut row; records F7 there, closes settings and
# presses F7 (first row "New tab": "+" at 766,200 in a 1296x839 window → the new tab panel opens).
# Off-screen, posted input only.
param(
    [string]$Language = "russian",
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-settings-pages",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\settings-pages",
    [int]$RecordX = -1,
    [int]$RecordY = -1
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Use-Offscreen
$env:PILOT_TEST_INPUT = "1"
Add-Type 'using System; using System.Runtime.InteropServices; public static class Client { [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; } [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r); }' -ErrorAction SilentlyContinue
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
New-Item -ItemType Directory $Profile | Out-Null
('{ "language": "' + $Language + '" }') | Set-Content -Encoding UTF8 "$Profile\settings.json"
try {
    Start-Pilot @("--pilot-profile=$Profile", "--url=about:blank") "$Out-$Language" 6
    $s = Get-PilotScale
    $r = New-Object Client+RECT
    [Client]::GetClientRect((Get-PilotProcess).MainWindowHandle, [ref]$r) | Out-Null
    $w = $r.R / $s; $h = $r.B / $s
    Post-Click ([int]((260 - 10 - 17) * $s)) ([int]($r.B - 27 * $s))
    Step "general" 800
    $width = [Math]::Min(780, $w - 32)
    $left = $w / 2 - $width / 2
    $top = [Math]::Max($h * 0.08, 44)
    $navX = $left + 18 + 60
    $navY = $top + 16 + 22 + 6 + 8 + 6
    $pages = "general", "appearance", "privacy", "permissions", "passwords", "shortcuts", "about"
    for ($i = 1; $i -lt $pages.Count; $i++) {
        Post-Click ([int]($navX * $s)) ([int](($navY + $i * 32 + 15) * $s))
        Step $pages[$i] 500
    }
    if ($RecordX -ge 0) {
        Post-Click ([int]($navX * $s)) ([int](($navY + 5 * 32 + 15) * $s))
        Step "shortcuts" 400
        Post-Click ([int]($RecordX * $s)) ([int]($RecordY * $s))
        Step "recording" 400
        Post-Key 0x76  # F7
        Step "recorded" 500
        Post-Key 0x1B  # Esc closes settings
        Step "closed" 400
        Post-Key 0x76
        Step "f7-opens" 600
    }
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
if ($RecordX -ge 0) {
    # Settings are written on exit at the latest.
    $saved = Get-Content -Raw "$Profile\settings.json" | ConvertFrom-Json
    Write-Host "settings.json shortcuts: $($saved.shortcuts | ConvertTo-Json -Compress)"
}
