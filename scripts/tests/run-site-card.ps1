# Site card (ui.rs site_button_ui / site_card, site.rs): the lock left of the address opens the
# connection, certificate and permissions of the site. Off-screen, posted input only.
# -Button "x,y": the lock (DIP from the window's top-left); without it — only the first screenshot.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-site",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\site",
    [string]$Page    = "https://example.com/",
    [string]$Button  = "",
    # Clicks inside the open card, in order ("x,y;x,y"), a screenshot after each.
    [string]$Then    = "",
    # Then find the certificate window of this Pilot (a dialog, class #32770), report and close it.
    [switch]$Certificate
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
New-Item -ItemType Directory $Profile -ErrorAction SilentlyContinue | Out-Null
Use-Offscreen
$pilotArgs = @("--pilot-profile=$Profile", "--url=$Page", "--no-proxy-server")
function At([string]$xy) { $s = Get-PilotScale; $x, $y = $xy -split ','; @([int]([int]$x * $s), [int]([int]$y * $s)) }
try {
    Start-Pilot $pilotArgs $Out 8 "$Out.log"
    Step "1-page" 0
    if ($Button) {
        $x, $y = At $Button
        Post-Move $x $y; Start-Sleep -Milliseconds 300; Post-Click $x $y
        Step "2-card" 800
        $i = 3
        foreach ($xy in ($Then -split ';' | Where-Object { $_ })) {
            $x, $y = At $xy
            Post-Move $x $y; Start-Sleep -Milliseconds 300; Post-Click $x $y
            Step "$i-click" 800
            $i++
        }
    }
    if ($Certificate) {
        Add-Type 'using System; using System.Text; using System.Runtime.InteropServices; public static class Win { public delegate bool Proc(IntPtr h, IntPtr l); [DllImport("user32.dll")] public static extern bool EnumWindows(Proc p, IntPtr l); [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder b, int n); [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid); [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder b, int n); [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h); }' -ErrorAction SilentlyContinue
        $found = @()
        [Win]::EnumWindows({ param($h, $l) $id = 0; [Win]::GetWindowThreadProcessId($h, [ref]$id) | Out-Null
            if ($id -eq (Get-PilotProcess).Id) { $b = New-Object System.Text.StringBuilder 256; [Win]::GetWindowText($h, $b, 256) | Out-Null
                $c = New-Object System.Text.StringBuilder 64; [Win]::GetClassName($h, $c, 64) | Out-Null
                if ($c.ToString() -eq "#32770" -and [Win]::IsWindowVisible($h)) { $script:found += $h; Write-Host ("certificate window: '{0}'" -f $b) } }
            $true }, [IntPtr]::Zero) | Out-Null
        foreach ($h in $script:found) { [W]::PostMessage($h, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null }
        if (-not $script:found) { Write-Host "certificate window: NOT FOUND" }
        Start-Sleep -Milliseconds 500
    }
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
(Get-Content "$Profile\settings.json" -Raw -ErrorAction SilentlyContinue | ConvertFrom-Json).site_permissions | ConvertTo-Json -Compress
