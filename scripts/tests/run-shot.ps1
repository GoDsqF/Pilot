# Launch the app, screenshot ONLY its window, optionally type into it, close it normally.
param(
    [string]$Exe  = "$(Split-Path (Split-Path $PSScriptRoot))\target\bundle\pilot.exe",
    [string]$Name = "pilot",
    [string]$Shot = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\shot.png",
    [string]$Type = "",
    [int]$Wait = 8
)
New-Item -ItemType Directory -Force (Split-Path $Shot) | Out-Null
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class W {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
  [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h, int x, int y, int w, int h2, bool r);
}
"@

# PrintWindow renders our window only and never reads the screen, so other apps cannot end up in the shot.
function Save-Window($hwnd, $path) {
    $r = New-Object W+RECT
    if (-not [W]::GetWindowRect($hwnd, [ref]$r)) { throw "no window rect" }
    $w = $r.R - $r.L; $h = $r.B - $r.T
    $bmp = New-Object System.Drawing.Bitmap($w, $h)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $hdc = $g.GetHdc()
    $ok = [W]::PrintWindow($hwnd, $hdc, 2)
    $g.ReleaseHdc($hdc)
    if ($ok) { $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png) }
    $g.Dispose(); $bmp.Dispose()
    Write-Host ("screenshot: {0} ({1}x{2}) ok={3}" -f $path, $w, $h, $ok)
}


$p = Start-Process -FilePath $Exe -PassThru
Start-Sleep -Seconds $Wait
$p.Refresh()
if ($p.HasExited) { Write-Host ("EXITED EARLY code={0}" -f $p.ExitCode); exit 1 }
$hwnd = $p.MainWindowHandle
Write-Host ("PID: {0}  title: '{1}'" -f $p.Id, $p.MainWindowTitle)
Save-Window $hwnd $Shot

if ($Type) {
    [W]::SetForegroundWindow($hwnd) | Out-Null
    Start-Sleep -Milliseconds 300
    # Keys go to whatever is focused: never type unless our window is in front.
    if ([W]::GetForegroundWindow() -ne $hwnd) { Write-Host "SKIP typing: window is not in front" }
    else {
        # SendKeys delivers letters as VK_PACKET, which no shortcut can match: press real keys.
        [W]::keybd_event(0x11, 0, 0, [UIntPtr]::Zero)
        [W]::keybd_event(0x4C, 0, 0, [UIntPtr]::Zero)
        [W]::keybd_event(0x4C, 0, 2, [UIntPtr]::Zero)
        [W]::keybd_event(0x11, 0, 2, [UIntPtr]::Zero)
        Start-Sleep -Milliseconds 500
        [System.Windows.Forms.SendKeys]::SendWait($Type)
        Start-Sleep -Milliseconds 500
        Save-Window $hwnd ($Shot -replace '\.png$', '-entered.png')
        [System.Windows.Forms.SendKeys]::SendWait("{ENTER}")
        Start-Sleep -Seconds 4
        $p.Refresh()
        Write-Host ("after typing, title: '{0}'" -f $p.MainWindowTitle)
        Save-Window $hwnd ($Shot -replace '\.png$', '-typed.png')

        [System.Windows.Forms.SendKeys]::SendWait("%{LEFT}")
        Start-Sleep -Seconds 3
        $p.Refresh()
        Write-Host ("after Alt+Left, title: '{0}'" -f $p.MainWindowTitle)

        $r = New-Object W+RECT
        [W]::GetWindowRect($hwnd, [ref]$r) | Out-Null
        [W]::MoveWindow($hwnd, $r.L, $r.T, 900, 560, $true) | Out-Null
        Start-Sleep -Seconds 1
        Save-Window $hwnd ($Shot -replace '\.png$', '-resized.png')
    }
}

$p.CloseMainWindow() | Out-Null
if ($p.WaitForExit(10000)) { Write-Host ("closed cleanly, exit code {0}" -f $p.ExitCode) }
else {
    # Only this instance and its children: the user may have their own Pilot open.
    Write-Host "DID NOT EXIT in 10s, forcing"
    Get-CimInstance Win32_Process -Filter "ParentProcessId=$($p.Id)" | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
    Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
}
