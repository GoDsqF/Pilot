# A YouTube video with a pre-roll ad: does it start with the blocker on? Clean profile: "Reject all" in
# the consent dialog first. -Off: the blocker is off (comparison). Posted input (PILOT_TEST_INPUT).
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-adblock",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\youtube",
    [string]$Url     = "https://www.youtube.com/watch?v=YpmJlZJX-h8",
    [switch]$Off
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Add-Type 'using System; using System.Runtime.InteropServices; public static class Sync { [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr h, uint m, IntPtr w, IntPtr l); }' -ErrorAction SilentlyContinue
function Send-Click([int]$x, [int]$y) {
    $h = (Get-PilotProcess).MainWindowHandle
    $l = [IntPtr](($y -shl 16) -bor ($x -band 0xFFFF))
    [Sync]::SendMessage($h, 0x0200, [IntPtr]::Zero, $l) | Out-Null
    [Sync]::SendMessage($h, 0x0201, [IntPtr]1, $l) | Out-Null
    [Sync]::SendMessage($h, 0x0202, [IntPtr]::Zero, $l) | Out-Null
}
$adblock = if ($Off) { 'false' } else { 'true' }
"{ `"adblock`": $adblock }" | Set-Content -Encoding UTF8 "$Profile\settings.json"
'{ "version": 1, "tabs": [] }' | Set-Content -Encoding UTF8 "$Profile\session.json"
$env:PILOT_TEST_INPUT = "1"
try {
    Start-Pilot @("--pilot-profile=$Profile", "--url=$Url") $Out 10 "$Out.log"
    Step "1-open" 0
    Send-Click 782 753
    Step "2-after-consent" 15000
    Step "3-later" 10000
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
Remove-Item Env:PILOT_TEST_INPUT
