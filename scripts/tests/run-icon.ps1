# Pilot's window carries its own icon (Alt+Tab, taskbar): WM_GETICON small and big are set.
# Off-screen, no input: can run while the PC is in use.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\icon"
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class Ico {
  [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
}
"@
Use-Offscreen
Remove-Item -Recurse -Force $Profile -ErrorAction SilentlyContinue
$fail = 0
try {
    Start-Pilot @("--url=about:blank", "--pilot-profile=$Profile") $Out 6
    $hwnd = (Get-PilotProcess).MainWindowHandle
    foreach ($kind in @(@{ Name = "small"; W = 0 }, @{ Name = "big"; W = 1 })) {
        $h = [Ico]::SendMessage($hwnd, 0x7F, [IntPtr]$kind.W, [IntPtr]::Zero)   # WM_GETICON
        if ($h -eq [IntPtr]::Zero) { Write-Host "FAIL $($kind.Name): no icon"; $fail++; continue }
        $icon = [System.Drawing.Icon]::FromHandle($h)
        $icon.ToBitmap().Save("$Out-$($kind.Name).png", [System.Drawing.Imaging.ImageFormat]::Png)
        Write-Host ("OK   {0}: {1}x{2}" -f $kind.Name, $icon.Width, $icon.Height)
    }
} catch { Write-Host "STOPPED: $_"; $fail++ }
Stop-Pilot
if ($fail) { Write-Host "icon: $fail failed"; exit 1 } else { Write-Host "icon: all passed" }
