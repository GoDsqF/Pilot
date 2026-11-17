# Helpers for Pilot UI checks. Screenshots ONLY Pilot's window (PrintWindow), never the screen.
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
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
  [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref POINT p);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern bool GetCursorPos(out POINT p);
  [DllImport("user32.dll")] public static extern void mouse_event(uint flags, int dx, int dy, int data, UIntPtr extra);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
}
"@

# Screenshots and logs of test runs go here (ignored by git, like the rest of target).
New-Item -ItemType Directory -Force "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out" | Out-Null

$script:Exe = if ($env:PILOT_EXE) { $env:PILOT_EXE } else { "$(Split-Path (Split-Path $PSScriptRoot))\target\bundle\pilot.exe" }
$script:p = $null
$script:hwnd = [IntPtr]::Zero
$script:Out = ""

# $Log: stderr of the browser process ("[pilot] ..." lines) goes to this file.
# Tests are silent (the person at the PC hears nothing): --mute-audio unless PILOT_TEST_SOUND=1.
function Start-Pilot([string[]]$Arguments, [string]$Out, [int]$Wait = 6, [string]$Log = "") {
    $script:Out = $Out
    if ($env:PILOT_TEST_SOUND -ne "1" -and $Arguments -notcontains "--mute-audio") { $Arguments += "--mute-audio" }
    if ($Log) {
        $script:p = Start-Process -FilePath $script:Exe -ArgumentList $Arguments -PassThru -RedirectStandardError $Log
    } else {
        $script:p = Start-Process -FilePath $script:Exe -ArgumentList $Arguments -PassThru
    }
    Start-Sleep -Seconds $Wait
    $script:p.Refresh()
    if ($script:p.HasExited) { throw ("EXITED EARLY code={0}" -f $script:p.ExitCode) }
    $script:hwnd = $script:p.MainWindowHandle
    if (-not $script:Offscreen) { [W]::SetForegroundWindow($script:hwnd) | Out-Null }
    Start-Sleep -Milliseconds 300
}

# Off-screen mode: Pilot's window opens beyond the screen edge, without focus or a taskbar button
# (PILOT_TEST_OFFSCREEN, gfx.rs), so the person at the PC sees nothing. Posted input (Post-*) and
# screenshots work; real input (Press, Type-Text, Click, Wheel, Move-Cursor) needs the window in
# front and throws. Call before Start-Pilot.
function Use-Offscreen {
    $script:Offscreen = $true
    $env:PILOT_TEST_OFFSCREEN = "1"
    $env:PILOT_TEST_INPUT = "1"
}

function Assert-OnScreen {
    if ($script:Offscreen) { throw "real input in off-screen mode: use Post-* or drop Use-Offscreen" }
}

function Save-Window([string]$name) {
    $r = New-Object W+RECT
    [W]::GetWindowRect($script:hwnd, [ref]$r) | Out-Null
    $bmp = New-Object System.Drawing.Bitmap(($r.R - $r.L), ($r.B - $r.T))
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $hdc = $g.GetHdc()
    [W]::PrintWindow($script:hwnd, $hdc, 2) | Out-Null
    $g.ReleaseHdc($hdc)
    $bmp.Save("$($script:Out)-$name.png", [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose()
}

# Real key presses: SendKeys sends letters as VK_PACKET, shortcuts never see them.
function Press([byte[]]$keys) {
    Assert-OnScreen
    if ([W]::GetForegroundWindow() -ne $script:hwnd) { throw "window is not in front, stop typing" }
    foreach ($k in $keys) { [W]::keybd_event($k, 0, 0, [UIntPtr]::Zero) }
    [array]::Reverse($keys)
    foreach ($k in $keys) { [W]::keybd_event($k, 0, 2, [UIntPtr]::Zero) }
}

function Type-Text([string]$text) {
    Assert-OnScreen
    if ([W]::GetForegroundWindow() -ne $script:hwnd) { throw "window is not in front, stop typing" }
    [System.Windows.Forms.SendKeys]::SendWait($text)
}

# Moves the real cursor to client coordinates of Pilot's window.
function Move-Cursor([int]$x, [int]$y) {
    Assert-OnScreen
    $pt = New-Object W+POINT
    $pt.X = $x; $pt.Y = $y
    [W]::ClientToScreen($script:hwnd, [ref]$pt) | Out-Null
    [W]::SetCursorPos($pt.X, $pt.Y) | Out-Null
}

function Click([int]$x, [int]$y) {
    Move-Cursor $x $y
    Start-Sleep -Milliseconds 50
    [W]::mouse_event(0x0002, 0, 0, 0, [UIntPtr]::Zero)
    [W]::mouse_event(0x0004, 0, 0, 0, [UIntPtr]::Zero)
}

function Wheel([int]$x, [int]$y, [int]$notches) {
    Move-Cursor $x $y
    Start-Sleep -Milliseconds 50
    [W]::mouse_event(0x0800, 0, 0, -120 * $notches, [UIntPtr]::Zero)
}

# Window scale (DPI / 96): DIP -> client pixels.
function Get-PilotScale {
    Add-Type 'using System; using System.Runtime.InteropServices; public static class Dpi { [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h); }' -ErrorAction SilentlyContinue
    [Dpi]::GetDpiForWindow($script:hwnd) / 96.0
}

# Hands-off input: messages posted to Pilot's window only. The real cursor and keyboard are untouched,
# so these work while the PC is in use. Coordinates are client pixels.
function Post-Move([int]$x, [int]$y) {
    [W]::PostMessage($script:hwnd, 0x0200, [IntPtr]::Zero, [IntPtr](($y -shl 16) -bor ($x -band 0xFFFF))) | Out-Null
}

function Post-Click([int]$x, [int]$y) {
    $l = [IntPtr](($y -shl 16) -bor ($x -band 0xFFFF))
    [W]::PostMessage($script:hwnd, 0x0200, [IntPtr]::Zero, $l) | Out-Null
    [W]::PostMessage($script:hwnd, 0x0201, [IntPtr]1, $l) | Out-Null
    [W]::PostMessage($script:hwnd, 0x0202, [IntPtr]::Zero, $l) | Out-Null
}

function Post-RightClick([int]$x, [int]$y) {
    $l = [IntPtr](($y -shl 16) -bor ($x -band 0xFFFF))
    [W]::PostMessage($script:hwnd, 0x0200, [IntPtr]::Zero, $l) | Out-Null
    [W]::PostMessage($script:hwnd, 0x0204, [IntPtr]2, $l) | Out-Null
    [W]::PostMessage($script:hwnd, 0x0205, [IntPtr]::Zero, $l) | Out-Null
}

# A drag with the left button, in steps (egui starts a drag only after the pointer has moved).
function Post-Drag([int]$x, [int]$y, [int]$toX, [int]$toY, [int]$steps = 8) {
    $at = { param($px, $py) [IntPtr](($py -shl 16) -bor ($px -band 0xFFFF)) }
    [W]::PostMessage($script:hwnd, 0x0200, [IntPtr]::Zero, (& $at $x $y)) | Out-Null
    Start-Sleep -Milliseconds 60
    [W]::PostMessage($script:hwnd, 0x0201, [IntPtr]1, (& $at $x $y)) | Out-Null
    foreach ($step in 1..$steps) {
        Start-Sleep -Milliseconds 40
        $px = [int]($x + ($toX - $x) * $step / $steps); $py = [int]($y + ($toY - $y) * $step / $steps)
        [W]::PostMessage($script:hwnd, 0x0200, [IntPtr]1, (& $at $px $py)) | Out-Null
    }
    Start-Sleep -Milliseconds 60
    [W]::PostMessage($script:hwnd, 0x0202, [IntPtr]::Zero, (& $at $toX $toY)) | Out-Null
}

function Post-Key([int]$vk) {
    [W]::PostMessage($script:hwnd, 0x0100, [IntPtr]$vk, [IntPtr]1) | Out-Null
    [W]::PostMessage($script:hwnd, 0x0101, [IntPtr]$vk, [IntPtr]0xC0000001) | Out-Null
}

function Step([string]$name, [int]$wait) {
    Start-Sleep -Milliseconds $wait
    $script:p.Refresh()
    Write-Host ("{0,-14} title: '{1}'" -f $name, $script:p.MainWindowTitle)
    Save-Window $name
}

# Only the processes of the instance this script started: the user may have their own Pilot open.
function Get-PilotTree {
    if (-not $script:p) { return @() }
    $ids = @($script:p.Id) + @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$($script:p.Id)" | ForEach-Object { [int]$_.ProcessId })
    $ids | ForEach-Object { Get-Process -Id $_ -ErrorAction SilentlyContinue }
}

function Get-PilotProcess { $script:p }

function Get-PilotCpuMs {
    $t = 0; Get-PilotTree | ForEach-Object { $t += $_.TotalProcessorTime.TotalMilliseconds }; $t
}

function Stop-Pilot {
    if (-not $script:p -or $script:p.HasExited) { return }
    $tree = @(Get-PilotTree)
    $script:p.CloseMainWindow() | Out-Null
    if ($script:p.WaitForExit(10000)) { Write-Host ("closed cleanly, exit code {0}" -f $script:p.ExitCode) }
    else { Write-Host "DID NOT EXIT in 10s, forcing"; $tree | Stop-Process -Force -ErrorAction SilentlyContinue }
    Start-Sleep -Milliseconds 500
    $tree | Where-Object { -not $_.HasExited } | ForEach-Object { Write-Host ("leftover pid {0}" -f $_.Id) }
}

$VK = @{ ESC = 0x1B; ALT = 0x12; DOWN = 0x28; CTRL = 0x11; SHIFT = 0x10; ENTER = 0x0D; TAB = 0x09; D = 0x44; T = 0x54; W = 0x57; N1 = 0x31; N2 = 0x32 }
Export-ModuleMember -Function * -Variable VK
