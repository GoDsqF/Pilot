# Interface language (i18n.rs, Settings → Language): Pilot starts in English and in Russian,
# screenshots of the sidebar and the settings panel for both. Off-screen, posted input only.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-lang",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\lang"
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Use-Offscreen
Add-Type 'using System; using System.Runtime.InteropServices; public static class Client { [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; } [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r); }' -ErrorAction SilentlyContinue
foreach ($lang in "english", "russian") {
    Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
    New-Item -ItemType Directory $Profile | Out-Null
    ('{ "language": "' + $lang + '" }') | Set-Content -Encoding UTF8 "$Profile\settings.json"
    try {
        Start-Pilot @("--pilot-profile=$Profile", "--url=about:blank") "$Out-$lang" 6
        Step "main" 300
        $s = Get-PilotScale
        $r = New-Object Client+RECT
        [Client]::GetClientRect((Get-PilotProcess).MainWindowHandle, [ref]$r) | Out-Null
        Post-Click ([int]((260 - 10 - 17) * $s)) ([int]($r.B - 27 * $s))
        Step "settings" 800
    } catch { Write-Host "STOPPED: $_" }
    Stop-Pilot
}
