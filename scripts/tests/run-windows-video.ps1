# Page frames of window A while window B is busy (the person works in a second window while a
# video plays in the first). Off screen, posted input only. Serve scripts/tests/pages on 8765 first.
# Phases: A alone; B open with an idle launcher; B showing a page that changes every frame;
# B's sidebar under a moving mouse (UI redraws); the mouse over B's page. Prints A's page frame rate
# and gaps per phase. -ExtraTabs adds sleeping tabs (a long-lived profile has thousands).
param(
    [string]$Pages   = "http://127.0.0.1:8765",
    [string]$Exe     = "$(Split-Path (Split-Path $PSScriptRoot))\target\bundle-release\pilot.exe",
    [int]$Seconds    = 8,
    # Sleeping tabs in the same space, like a long-lived profile (the sidebar lists them all).
    [int]$ExtraTabs  = 0
)
$ErrorActionPreference = "Stop"
$env:PILOT_EXE = $Exe
Import-Module "$PSScriptRoot\pilot-test.psm1" -Force -DisableNameChecking
Add-Type @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class TwoWindows {
    private delegate bool Visitor(IntPtr hwnd, IntPtr context);
    [DllImport("user32.dll")] private static extern bool EnumWindows(Visitor visit, IntPtr context);
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr hwnd, out int pid);
    [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hwnd, uint msg, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern int GetWindowText(IntPtr hwnd, StringBuilder text, int capacity);
    [StructLayout(LayoutKind.Sequential)] private struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] private static extern bool GetClientRect(IntPtr hwnd, out Rect rect);
    public static int[] ClientSize(IntPtr hwnd) { Rect r; GetClientRect(hwnd, out r); return new int[] { r.Right, r.Bottom }; }
    public static IntPtr[] Of(int pid) {
        var windows = new List<IntPtr>();
        EnumWindows((hwnd, _) => {
            int owner; GetWindowThreadProcessId(hwnd, out owner);
            var text = new StringBuilder(512); GetWindowText(hwnd, text, text.Capacity);
            if (owner == pid && IsWindowVisible(hwnd) && text.Length > 0) windows.Add(hwnd);
            return true;
        }, IntPtr.Zero);
        return windows.ToArray();
    }
}
"@
function Post([IntPtr]$H, [uint32]$Msg, [long]$WParam = 0, [long]$LParam = 0) { [void][TwoWindows]::PostMessage($H, $Msg, [IntPtr]$WParam, [IntPtr]$LParam) }
function Click-At([IntPtr]$H, [int]$X, [int]$Y) {
    $position = ($Y -shl 16) -bor $X
    Post $H 0x0200 0 $position; Post $H 0x0201 1 $position; Post $H 0x0202 0 $position
}
function Pct([double[]]$sorted, [double]$p) {
    if ($sorted.Count -eq 0) { return 0 }
    $sorted[[math]::Min($sorted.Count - 1, [int][math]::Floor($p * $sorted.Count))]
}
function Report([string]$name, [string[]]$lines, [double]$wall) {
    $times = New-Object System.Collections.Generic.List[double]
    $redrawsA = 0; $redrawsB = 0; $last = -1; $work = 0.0; $import = 0.0; $imports = 0; $viewUs = 0.0; $uiUs = 0.0; $presentUs = 0.0
    foreach ($line in $lines) {
        if ($line -notmatch '^(\d+) .* page=(\d+) .* wnd=(\d+)') { continue }
        $time = $Matches[1]; $page = $Matches[2]; $window = $Matches[3]
        if ($line -match 'work=(\d+)us') { $work += [double]$Matches[1] }
        if ($line -match 'import=(\d+)us/(\d+)') { $import += [double]$Matches[1]; $imports += [int]$Matches[2] }
        if ($line -match 'view=(\d+)us ui=(\d+)us') { $viewUs += [double]$Matches[1]; $uiUs += [double]$Matches[2] }
        if ($line -match 'present=(\d+)us') { $presentUs += [double]$Matches[1] }
        $Matches = @{ 1 = $time; 2 = $page; 3 = $window }
        if ($Matches[3] -ne "0") { $redrawsB++; continue }
        $redrawsA++
        if ([int64]$Matches[2] -ne $last) { $times.Add([double]$Matches[1] / 1000.0); $last = [int64]$Matches[2] }
    }
    $gaps = New-Object System.Collections.Generic.List[double]
    for ($i = 1; $i -lt $times.Count; $i++) { $gaps.Add($times[$i] - $times[$i - 1]) }
    $g = [double[]]($gaps | Sort-Object)
    Write-Host ("{0}: A {1:N1} page frames/s, A {2:N1} redraws/s, B {3:N1} redraws/s" -f $name, ($times.Count / $wall), ($redrawsA / $wall), ($redrawsB / $wall))
    Write-Host ("  main thread ms/s: redraws {0:N0}, page frame copies {1:N0} ({2:N0} copies/s, {3:N2} ms each)" -f ($work / 1000 / $wall), ($import / 1000 / $wall), ($imports / $wall), ($(if ($imports) { $import / 1000 / $imports } else { 0 })))
    $n = [Math]::Max(1, $redrawsA + $redrawsB)
    Write-Host ("  per redraw us: tab view {0:N0}, interface {1:N0}, present {2:N0}, total {3:N0}" -f ($viewUs / $n), ($uiUs / $n), ($presentUs / $n), ($work / $n))
    Write-Host ("  A frame gap ms: median {0:N1}  p95 {1:N1}  p99 {2:N1}  max {3:N1}  (>50 ms: {4})" -f (Pct $g 0.5), (Pct $g 0.95), (Pct $g 0.99), ($g | Select-Object -Last 1), @($g | Where-Object { $_ -gt 50 }).Count)
}

$out = "$(Split-Path (Split-Path $PSScriptRoot))\target\test-out\windows-video"
$profile = "$out-profile-$([Guid]::NewGuid())"
$frames = "$out-frames.log"
New-Item -ItemType Directory $profile | Out-Null
Remove-Item $frames -ErrorAction SilentlyContinue
$tabs = @(@{ url = "$Pages/anim-test.html?quiet"; title = "Animation test" })
function Letters([int]$n) { $s = ""; do { $s = [char](97 + $n % 26) + $s; $n = [Math]::Floor($n / 26) } while ($n -gt 0); $s }
$tabs += @(1..$ExtraTabs | Where-Object { $_ -gt 0 } | ForEach-Object { $name = Letters $_; @{ url = "$Pages/close-test.html?cached=$name"; title = "Cached tab $name" } })
$session = @{ version = 1; active = 0; tabs = $tabs }
$settings = @{ language = "english"; shortcuts = @{ new_window = @("F7") } }
$history = @{ entries = @(@{ url = "$Pages/anim-test.html?quiet&second"; title = "Fixture 9" }) }
[IO.File]::WriteAllText("$profile\session.json", ($session | ConvertTo-Json -Depth 5))
[IO.File]::WriteAllText("$profile\settings.json", ($settings | ConvertTo-Json -Depth 5))
[IO.File]::WriteAllText("$profile\history.json", ($history | ConvertTo-Json -Depth 5))
$env:PILOT_FRAME_LOG = $frames
Use-Offscreen
function Measure-Phase([string]$name, [scriptblock]$during = $null) {
    $skip = @(Get-Content $frames).Count
    $t0 = [Diagnostics.Stopwatch]::StartNew()
    while ($t0.Elapsed.TotalSeconds -lt $Seconds) {
        if ($during) { & $during } else { Start-Sleep -Milliseconds 100 }
    }
    $wall = $t0.Elapsed.TotalSeconds
    Report $name @(Get-Content $frames | Select-Object -Skip $skip) $wall
}
try {
    Start-Pilot @("--pilot-profile=$profile", "--no-proxy-server") $out 7
    $pilotPid = (Get-PilotProcess).Id
    $a = @([TwoWindows]::Of($pilotPid))[0]
    Measure-Phase "1 A alone"
    Post $a 0x0100 0x76 1; Post $a 0x0101 0x76 0xC0000001L
    $deadline = (Get-Date).AddSeconds(15)
    $posted = Get-Date
    do {
        Start-Sleep -Milliseconds 250
        $b = @([TwoWindows]::Of($pilotPid) | Where-Object { $_ -ne $a })[0]
        # A posted key is sometimes lost: press again.
        if (!$b -and ((Get-Date) - $posted).TotalSeconds -gt 4) { Post $a 0x0100 0x76 1; Post $a 0x0101 0x76 0xC0000001L; $posted = Get-Date }
    } while (!$b -and (Get-Date) -lt $deadline)
    Start-Sleep -Seconds 1
    if (!$b) { throw "the second window did not open" }
    Measure-Phase "2 B open, launcher"
    # Open the seeded fixture in B: type its digit into the launcher, pick row 1. The digit must not
    # occur in A's address (127.0.0.1:8765), or row 1 is A's tab and the click moves it into B.
    $size = [TwoWindows]::ClientSize($b); $scale = Get-PilotScale
    $top = [Math]::Max(44 * $scale, $size[1] * 0.2)
    Click-At $b ($size[0] / 2) ($top + 25 * $scale); Start-Sleep -Milliseconds 200
    Post $b 0x0100 0x39 1; Start-Sleep -Milliseconds 200; Post $b 0x0101 0x39 0xC0000001L; Start-Sleep -Milliseconds 400
    Click-At $b ($size[0] / 2) ($top + 110 * $scale)
    Start-Sleep -Seconds 3
    Measure-Phase "3 B animated page"
    $script:x = 0
    Measure-Phase "4 B animated page + mouse over B sidebar" {
        $script:x = ($script:x + 7) % 200
        Post $b 0x0200 0 (((300 + $script:x) -shl 16) -bor (40 + $script:x))
        Start-Sleep -Milliseconds 8
    }
    $script:x = 0
    Measure-Phase "5 B animated page + mouse over B page" {
        $script:x = ($script:x + 7) % 300
        Post $b 0x0200 0 (((300 + $script:x) -shl 16) -bor (500 + $script:x))
        Start-Sleep -Milliseconds 8
    }
} finally {
    # Pilot exits with its last window: close B first, then A.
    if ($b) { Post $b 0x0010; Start-Sleep -Milliseconds 500 }
    Stop-Pilot | Out-Null
    Remove-Item Env:PILOT_FRAME_LOG, Env:PILOT_EXE -ErrorAction SilentlyContinue
    Remove-Item Env:PILOT_TEST_OFFSCREEN, Env:PILOT_TEST_INPUT -ErrorAction SilentlyContinue
}
