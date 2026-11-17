# Settings → Загрузки → "Изменить…": does Chromium's folder dialog open for windowless pages?
# Finds a dialog window (#32770) of the Pilot process, then closes it. Posted input only.
param(
    [string]$Profile = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-profile-downloads",
    [string]$Out     = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\folder",
    # "Изменить…" after scrolling (DIP); empty — only a screenshot to find it.
    [string]$Change  = "",
    [int]$Notches    = 3,
    # Instead: the page's <input type=file> (upload-test.html) — does its dialog open?
    [switch]$Upload
)
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
$env:PILOT_TEST_INPUT = "1"
Add-Type @'
using System; using System.Text; using System.Collections.Generic; using System.Runtime.InteropServices;
public static class Wins {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
    [StructLayout(LayoutKind.Sequential)] public struct PT { public int X, Y; }
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref PT p);
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc f, IntPtr l);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll")] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
    public static List<string> Dialogs(uint pid) {
        var found = new List<string>();
        EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); var c = new StringBuilder(64); GetClassName(h, c, 64);
            if (p == pid && c.ToString() == "#32770" && IsWindowVisible(h)) { var t = new StringBuilder(256); GetWindowText(h, t, 256); found.Add(h + " '" + t + "'"); }
            return true; }, IntPtr.Zero);
        return found;
    }
}
'@ -ErrorAction SilentlyContinue
if ($Upload) {
    try {
        Start-Pilot @("--pilot-profile=$Profile", "--url=http://127.0.0.1:8765/upload-test.html", "--no-proxy-server") $Out 5 "$Out.log"
        $s = Get-PilotScale
        # The input: page origin (sidebar 260 + margin 8, bar 28 + margin 8) + (40, 50) inside.
        $x = [int]((268 + 60) * $s); $y = [int]((36 + 50) * $s)
        Post-Move $x $y; Start-Sleep -Milliseconds 200; Post-Click $x $y
        Start-Sleep -Seconds 2
        $dialogs = [Wins]::Dialogs([uint32](Get-PilotProcess).Id)
        "dialogs: " + ($dialogs -join ', ')
        foreach ($d in $dialogs) { [Wins]::PostMessage([IntPtr]([long]($d -split ' ')[0]), 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null }
        Step "upload" 1000
    } catch { Write-Host "STOPPED: $_" }
    Stop-Pilot
    Remove-Item Env:PILOT_TEST_INPUT
    return
}
try {
    Start-Pilot @("--pilot-profile=$Profile", "--url=http://127.0.0.1:8765/settings-test.html", "--no-proxy-server") $Out 5 "$Out.log"
    $s = Get-PilotScale
    $h = (Get-PilotProcess).MainWindowHandle
    $r = New-Object Wins+RECT; [Wins]::GetClientRect($h, [ref]$r) | Out-Null
    $gx = [int]((260 - 10 - 17) * $s); $gy = [int]($r.B - 27 * $s)
    Post-Move $gx $gy; Start-Sleep -Milliseconds 200; Post-Click $gx $gy
    Start-Sleep -Milliseconds 600
    $pt = New-Object Wins+PT; $pt.X = [int]($r.R / 2); $pt.Y = [int]($r.B / 2)
    [Wins]::ClientToScreen($h, [ref]$pt) | Out-Null
    Post-Move ([int]($r.R / 2)) ([int]($r.B / 2))
    for ($i = 0; $i -lt $Notches; $i++) {
        [Wins]::PostMessage($h, 0x020A, [IntPtr](-120 -shl 16), [IntPtr](($pt.Y -shl 16) -bor ($pt.X -band 0xFFFF))) | Out-Null
        Start-Sleep -Milliseconds 50
    }
    Step "1-settings" 600
    if ($Change) {
        $x, $y = $Change -split ',' | ForEach-Object { [int]([int]$_ * $s) }
        Post-Move $x $y; Start-Sleep -Milliseconds 200; Post-Click $x $y
        Start-Sleep -Seconds 2
        $dialogs = [Wins]::Dialogs([uint32](Get-PilotProcess).Id)
        "dialogs: " + ($dialogs -join ', ')
        foreach ($d in $dialogs) { [Wins]::PostMessage([IntPtr]([long]($d -split ' ')[0]), 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null }
        Step "2-after" 1000
    }
} catch { Write-Host "STOPPED: $_" }
Stop-Pilot
Remove-Item Env:PILOT_TEST_INPUT
